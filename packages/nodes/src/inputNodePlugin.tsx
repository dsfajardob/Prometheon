import { useState } from 'react';
import type { ReactElement } from 'react';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AssetKind,
  FlowNode,
  FlowValue,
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
import {
  Ban,
  Braces,
  FileText,
  GitBranch,
  Inbox,
  Package,
} from 'lucide-react';
import { parseContractJson } from './jsonValue';
import { NodeCardShell } from './NodeCardShell';

const INPUT_ACCENT_CLASS: string =
  'border-sky-500/40 bg-sky-500/15 text-sky-300';

type EditableInputMode = 'Text' | 'Json' | 'Workspace' | 'Asset';
type InputModeTag = EditableInputMode | 'Skip';

const EDITABLE_INPUT_MODES: readonly EditableInputMode[] = [
  'Text',
  'Json',
  'Workspace',
  'Asset',
];

const ASSET_KINDS: readonly AssetKind[] = [
  'Text',
  'Code',
  'Image',
  'Video',
  'Model3d',
  'Log',
  'Binary',
];

interface ValueSummary {
  readonly mode: InputModeTag;
  readonly tone: BadgeTone;
  readonly primary: string;
  readonly secondary?: string;
}

function truncateText(text: string, maxLength: number): string {
  const normalized = text.replace(/\s+/g, ' ').trim();
  if (normalized.length <= maxLength) {
    return normalized;
  }
  return `${normalized.slice(0, Math.max(0, maxLength - 1))}…`;
}

function getInputModeTag(value: FlowValue): InputModeTag {
  if (value === 'Skip') {
    return 'Skip';
  }
  if ('Text' in value) {
    return 'Text';
  }
  if ('Json' in value) {
    return 'Json';
  }
  if ('Workspace' in value) {
    return 'Workspace';
  }
  if ('Asset' in value) {
    return 'Asset';
  }
  return value satisfies never;
}

function summarizeFlowValue(value: FlowValue): ValueSummary {
  if (value === 'Skip') {
    return {
      mode: 'Skip',
      tone: 'neutral',
      primary: 'Skip (no payload emitted)',
    };
  }

  if ('Text' in value) {
    const trimmed = value.Text.trim();
    return {
      mode: 'Text',
      tone: 'info',
      primary: trimmed.length > 0 ? truncateText(trimmed, 96) : '(empty text)',
    };
  }

  if ('Json' in value) {
    const serialized = JSON.stringify(value.Json);
    return {
      mode: 'Json',
      tone: 'accent',
      primary: truncateText(serialized, 96),
    };
  }

  if ('Workspace' in value) {
    const repoPath = value.Workspace.repo_root.trim();
    const hiddenRef = value.Workspace.hidden_ref.trim();
    const commitShort = value.Workspace.commit_sha.trim().slice(0, 10);
    const refParts: string[] = [];
    if (hiddenRef.length > 0) {
      refParts.push(hiddenRef);
    }
    if (commitShort.length > 0 && commitShort !== hiddenRef) {
      refParts.push(commitShort);
    }
    const secondary = refParts.length > 0 ? refParts.join(' · ') : 'HEAD';
    return {
      mode: 'Workspace',
      tone: 'warning',
      primary: repoPath.length > 0 ? repoPath : '(unset repo path)',
      secondary,
    };
  }

  if ('Asset' in value) {
    const filename = value.Asset.filename.trim();
    const hashPrefix = value.Asset.hash.trim().slice(0, 12);
    const secondary =
      hashPrefix.length > 0
        ? `${value.Asset.kind} · ${hashPrefix}`
        : `${value.Asset.kind} · unhashed`;
    return {
      mode: 'Asset',
      tone: 'success',
      primary: filename.length > 0 ? filename : '(unnamed asset)',
      secondary,
    };
  }

  return value satisfies never;
}

function renderModeIcon(mode: InputModeTag): ReactElement {
  switch (mode) {
    case 'Text':
      return <FileText className="h-3.5 w-3.5 shrink-0 text-sky-400" aria-hidden="true" />;
    case 'Json':
      return <Braces className="h-3.5 w-3.5 shrink-0 text-violet-400" aria-hidden="true" />;
    case 'Workspace':
      return <GitBranch className="h-3.5 w-3.5 shrink-0 text-amber-400" aria-hidden="true" />;
    case 'Asset':
      return <Package className="h-3.5 w-3.5 shrink-0 text-emerald-400" aria-hidden="true" />;
    case 'Skip':
      return <Ban className="h-3.5 w-3.5 shrink-0 text-slate-400" aria-hidden="true" />;
    default:
      return mode satisfies never;
  }
}

function parseAssetKind(raw: string): AssetKind | null {
  switch (raw) {
    case 'Text':
    case 'Code':
    case 'Image':
    case 'Video':
    case 'Model3d':
    case 'Log':
    case 'Binary':
      return raw;
    default:
      return null;
  }
}

function formatJsonDraft(value: FlowValue): string {
  if (value !== 'Skip' && 'Json' in value) {
    return JSON.stringify(value.Json, null, 2);
  }
  return '{}';
}

function createDefaultValueForMode(
  mode: EditableInputMode,
  nodeId: NodeId,
): FlowValue {
  switch (mode) {
    case 'Text':
      return { Text: 'Describe your task...' };
    case 'Json':
      return { Json: {} };
    case 'Workspace':
      return {
        Workspace: {
          repo_root: '',
          commit_sha: 'HEAD',
          hidden_ref: 'HEAD',
          diff_asset: null,
        },
      };
    case 'Asset':
      return {
        Asset: {
          hash: '',
          kind: 'Text',
          mime: 'text/plain',
          size_bytes: 0,
          filename: 'artifact.txt',
          producer_node: nodeId,
        },
      };
    default:
      return mode satisfies never;
  }
}

function InputNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const ports = inputNodePlugin.getPorts(node);

  if (!('Input' in node.kind)) {
    return (
      <NodeCardShell
        nodeId={node.id}
        title={node.label}
        kindLabel="Input"
        kindBadgeTone="info"
        accentClass={INPUT_ACCENT_CLASS}
        icon={<Inbox className="h-3.5 w-3.5" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
      >
        <p className="text-rose-300">Mismatched node kind for Input plugin.</p>
      </NodeCardShell>
    );
  }

  const summary = summarizeFlowValue(node.kind.Input.value);

  return (
    <NodeCardShell
      nodeId={node.id}
      title={node.label}
      kindLabel="Input"
      kindBadgeTone="info"
      accentClass={INPUT_ACCENT_CLASS}
      icon={<Inbox className="h-3.5 w-3.5" aria-hidden="true" />}
      selected={selected}
      runtime={runtime}
      inputs={ports.inputs}
      outputs={ports.outputs}
    >
      <div className="space-y-1.5">
        <div className="flex items-center gap-1.5">
          {renderModeIcon(summary.mode)}
          <Badge tone={summary.tone} testId={`input-value-mode-${node.id}`}>
            {summary.mode}
          </Badge>
        </div>
        <p
          data-testid={`input-preview-${node.id}`}
          className="line-clamp-2 break-words font-mono text-[11px] leading-4 text-slate-300"
          title={summary.primary}
        >
          {summary.primary}
        </p>
        {summary.secondary !== undefined ? (
          <p
            data-testid={`input-preview-meta-${node.id}`}
            className="truncate font-mono text-[10px] text-slate-400"
            title={summary.secondary}
          >
            {summary.secondary}
          </p>
        ) : null}
      </div>
    </NodeCardShell>
  );
}

function InputNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange } = props;
  const inputKind = 'Input' in node.kind ? node.kind.Input : null;
  const incomingJsonKey =
    inputKind !== null &&
    inputKind.value !== 'Skip' &&
    'Json' in inputKind.value
      ? JSON.stringify(inputKind.value.Json)
      : '';

  const [trackedNodeId, setTrackedNodeId] = useState<NodeId>(node.id);
  const [lastPropJsonKey, setLastPropJsonKey] =
    useState<string>(incomingJsonKey);
  const [jsonDraft, setJsonDraft] = useState<string>(() =>
    inputKind !== null ? formatJsonDraft(inputKind.value) : '{}',
  );
  const [jsonError, setJsonError] = useState<string | null>(null);

  if (trackedNodeId !== node.id) {
    setTrackedNodeId(node.id);
    setLastPropJsonKey(incomingJsonKey);
    setJsonDraft(inputKind !== null ? formatJsonDraft(inputKind.value) : '{}');
    setJsonError(null);
  } else if (incomingJsonKey !== lastPropJsonKey) {
    setLastPropJsonKey(incomingJsonKey);
    if (
      inputKind !== null &&
      inputKind.value !== 'Skip' &&
      'Json' in inputKind.value
    ) {
      const parsedDraft = parseContractJson(jsonDraft);
      if (
        !parsedDraft.ok ||
        JSON.stringify(parsedDraft.value) !== incomingJsonKey
      ) {
        setJsonDraft(formatJsonDraft(inputKind.value));
        setJsonError(null);
      }
    }
  }

  if (inputKind === null) {
    return (
      <p className="text-xs text-rose-300">
        Mismatched node kind for Input config editor.
      </p>
    );
  }

  const currentValue = inputKind.value;
  const currentMode = getInputModeTag(currentValue);

  function emitValueUpdate(nextValue: FlowValue): void {
    const nextKind: NodeKind = { Input: { value: nextValue } };
    const nextPorts = createDefaultPortsForKind(nextKind);
    onChange({
      ...node,
      kind: nextKind,
      inputs: nextPorts.inputs,
      outputs: nextPorts.outputs,
    });
  }

  function handleModeSelect(mode: EditableInputMode): void {
    if (mode === currentMode) {
      return;
    }
    const nextValue = createDefaultValueForMode(mode, node.id);
    if (mode === 'Json') {
      setJsonDraft(formatJsonDraft(nextValue));
      setJsonError(null);
    }
    emitValueUpdate(nextValue);
  }

  function renderValueEditor(value: FlowValue): ReactElement {
    if (value === 'Skip') {
      return (
        <p className="rounded-md border border-slate-800 bg-slate-900/70 px-3 py-2 text-xs text-slate-400">
          This input is set to Skip. Select a mode above to emit a typed value.
        </p>
      );
    }

    if ('Text' in value) {
      return (
        <div className="space-y-1.5">
          <label
            htmlFor={`input-text-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
          >
            Text Content
          </label>
          <textarea
            id={`input-text-${node.id}`}
            rows={4}
            value={value.Text}
            onChange={(event) => {
              emitValueUpdate({ Text: event.target.value });
            }}
            placeholder="Describe your task..."
            className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
          />
        </div>
      );
    }

    if ('Json' in value) {
      return (
        <div className="space-y-1.5">
          <label
            htmlFor={`input-json-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
          >
            JSON Payload
          </label>
          <textarea
            id={`input-json-${node.id}`}
            rows={5}
            value={jsonDraft}
            onChange={(event) => {
              const nextText = event.target.value;
              setJsonDraft(nextText);
              const parsed = parseContractJson(nextText);
              if (parsed.ok) {
                setJsonError(null);
                emitValueUpdate({ Json: parsed.value });
              } else {
                setJsonError(parsed.error);
              }
            }}
            placeholder='{"key": "value"}'
            className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
          />
          {jsonError !== null ? (
            <p
              role="alert"
              data-testid={`input-json-error-${node.id}`}
              className="text-[11px] text-rose-300"
            >
              {jsonError}
            </p>
          ) : null}
        </div>
      );
    }

    if ('Workspace' in value) {
      const workspace = value.Workspace;
      return (
        <div className="space-y-3">
          <div className="space-y-1">
            <label
              htmlFor={`input-workspace-repo-${node.id}`}
              className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
            >
              Local Repo Path
            </label>
            <input
              id={`input-workspace-repo-${node.id}`}
              type="text"
              value={workspace.repo_root}
              onChange={(event) => {
                emitValueUpdate({
                  Workspace: {
                    ...workspace,
                    repo_root: event.target.value,
                  },
                });
              }}
              placeholder="/path/to/local/repo"
              className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`input-workspace-sha-${node.id}`}
              className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
            >
              Base Commit SHA
            </label>
            <input
              id={`input-workspace-sha-${node.id}`}
              type="text"
              value={workspace.commit_sha}
              onChange={(event) => {
                emitValueUpdate({
                  Workspace: {
                    ...workspace,
                    commit_sha: event.target.value,
                  },
                });
              }}
              placeholder="HEAD"
              className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`input-workspace-ref-${node.id}`}
              className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
            >
              Git Ref
            </label>
            <input
              id={`input-workspace-ref-${node.id}`}
              type="text"
              value={workspace.hidden_ref}
              onChange={(event) => {
                emitValueUpdate({
                  Workspace: {
                    ...workspace,
                    hidden_ref: event.target.value,
                  },
                });
              }}
              placeholder="HEAD"
              className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
            />
          </div>
        </div>
      );
    }

    if ('Asset' in value) {
      const asset = value.Asset;
      return (
        <div className="space-y-3">
          <div className="space-y-1">
            <label
              htmlFor={`input-asset-filename-${node.id}`}
              className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
            >
              Filename
            </label>
            <input
              id={`input-asset-filename-${node.id}`}
              type="text"
              value={asset.filename}
              onChange={(event) => {
                emitValueUpdate({
                  Asset: {
                    ...asset,
                    filename: event.target.value,
                  },
                });
              }}
              placeholder="artifact.txt"
              className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
            />
          </div>
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <label
                htmlFor={`input-asset-kind-${node.id}`}
                className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
              >
                Asset Kind
              </label>
              <select
                id={`input-asset-kind-${node.id}`}
                value={asset.kind}
                onChange={(event) => {
                  const nextAssetKind = parseAssetKind(event.target.value);
                  if (nextAssetKind !== null) {
                    emitValueUpdate({
                      Asset: {
                        ...asset,
                        kind: nextAssetKind,
                      },
                    });
                  }
                }}
                className="w-full rounded-md border border-slate-700 bg-slate-950 px-2 py-1.5 text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
              >
                {ASSET_KINDS.map((kindOption) => (
                  <option key={kindOption} value={kindOption}>
                    {kindOption}
                  </option>
                ))}
              </select>
            </div>
            <div className="space-y-1">
              <label
                htmlFor={`input-asset-size-${node.id}`}
                className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
              >
                Size (bytes)
              </label>
              <input
                id={`input-asset-size-${node.id}`}
                type="number"
                min={0}
                step={1}
                value={asset.size_bytes}
                onChange={(event) => {
                  const parsed = Number.parseInt(event.target.value, 10);
                  const nextSize =
                    Number.isFinite(parsed) && parsed >= 0 ? parsed : 0;
                  emitValueUpdate({
                    Asset: {
                      ...asset,
                      size_bytes: nextSize,
                    },
                  });
                }}
                className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
              />
            </div>
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`input-asset-mime-${node.id}`}
              className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
            >
              MIME Type
            </label>
            <input
              id={`input-asset-mime-${node.id}`}
              type="text"
              value={asset.mime}
              onChange={(event) => {
                emitValueUpdate({
                  Asset: {
                    ...asset,
                    mime: event.target.value,
                  },
                });
              }}
              placeholder="text/plain"
              className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`input-asset-hash-${node.id}`}
              className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
            >
              BLAKE3 Hash
            </label>
            <input
              id={`input-asset-hash-${node.id}`}
              type="text"
              value={asset.hash}
              onChange={(event) => {
                emitValueUpdate({
                  Asset: {
                    ...asset,
                    hash: event.target.value,
                  },
                });
              }}
              placeholder="blake3 hex digest"
              className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
            />
          </div>
        </div>
      );
    }

    return value satisfies never;
  }

  return (
    <div className="space-y-4">
      <div className="space-y-1">
        <label
          htmlFor={`input-label-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
        >
          Node Label
        </label>
        <input
          id={`input-label-${node.id}`}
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
          Input Value Mode
        </span>
        <div className="grid grid-cols-4 gap-1.5">
          {EDITABLE_INPUT_MODES.map((mode) => (
            <Button
              key={mode}
              size="sm"
              variant={currentMode === mode ? 'primary' : 'secondary'}
              onClick={() => {
                handleModeSelect(mode);
              }}
              testId={`input-mode-${mode}`}
            >
              {mode}
            </Button>
          ))}
        </div>
      </div>

      {renderValueEditor(currentValue)}
    </div>
  );
}

export const inputNodePlugin: NodePlugin = {
  kind: 'Input',
  displayName: 'Input',
  description: 'Supplies typed text, JSON, workspace snapshot, or asset inputs.',
  accentClass: INPUT_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = {
      Input: {
        value: { Text: 'Describe your task...' },
      },
    };
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label: 'Input',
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
  CardComponent: InputNodeCard,
  ConfigEditorComponent: InputNodeConfigEditor,
};
