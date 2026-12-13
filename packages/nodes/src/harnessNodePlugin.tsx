import { useState } from 'react';
import type { ReactElement } from 'react';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowNode,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  PortSchema,
} from '@prometheon/contracts';
import { Badge, Button } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { Terminal } from 'lucide-react';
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
    stem === 'hermes'
  ) {
    return { label: stem, tone: 'info' };
  }

  if (lower.includes('fake') || lower.includes('fixture')) {
    return { label: basename, tone: 'accent' };
  }

  return { label: `custom: ${basename}`, tone: 'neutral' };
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
        kindLabel="Harness"
        kindBadgeTone="info"
        accentClass={HARNESS_ACCENT_CLASS}
        icon={<Terminal className="h-3.5 w-3.5" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
      >
        <p className="text-rose-300">Mismatched node kind for Harness plugin.</p>
      </NodeCardShell>
    );
  }

  const harness = node.kind.Harness;
  const profile = classifyCliProfile(harness.cli_bin);
  const globCount = harness.output_globs.length;
  const globLabel =
    globCount === 1 ? '1 output glob' : `${String(globCount)} output globs`;

  return (
    <NodeCardShell
      nodeId={node.id}
      title={node.label}
      kindLabel="Harness"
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
          <Badge tone={profile.tone} testId={`harness-profile-${node.id}`}>
            <span className="font-mono">{profile.label}</span>
          </Badge>
          <span
            data-testid={`harness-globs-${node.id}`}
            className="font-mono text-[10px] text-slate-400"
          >
            {globLabel}
          </span>
        </div>
        <p
          data-testid={`harness-prompt-preview-${node.id}`}
          title={harness.prompt_template}
          className="line-clamp-2 break-words text-[11px] leading-4 text-slate-300"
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
        Mismatched node kind for Harness config editor.
      </p>
    );
  }

  const currentHarness = harness;
  const currentBasename = extractBinaryBasename(currentHarness.cli_bin).toLowerCase();

  function emitHarnessUpdate(
    patch: Partial<{
      readonly cli_bin: string;
      readonly args_template: string[];
      readonly prompt_template: string;
      readonly output_globs: string[];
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
    onChange({
      ...node,
      kind: nextKind,
    });
  }

  return (
    <div className="space-y-4">
      <div className="space-y-1">
        <label
          htmlFor={`harness-label-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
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
          className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
        />
      </div>

      <div className="space-y-1.5">
        <span className="block text-[11px] font-medium uppercase tracking-wider text-slate-400">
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
          className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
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
          className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
        />
        <p className="text-[11px] text-slate-400">
          Inherits local host CLI session — zero credentials stored.
        </p>
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-args-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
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
          className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
        />
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-prompt-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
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
          className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
        />
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-globs-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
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
          className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
        />
      </div>
    </div>
  );
}

export const harnessNodePlugin: NodePlugin = {
  kind: 'Harness',
  displayName: 'Harness Agent',
  description:
    'Runs a local CLI harness session over an isolated git worktree.',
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
      label: 'Harness Agent',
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
