import { useState } from 'react';
import type { ReactElement } from 'react';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AssetKind,
  FlowInputMediaKind,
  FlowNode,
  FlowNodeUiMeta,
  FlowValue,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  PortSchema,
} from '@prometheon/contracts';
import { Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { joinClassNames } from './classNames';
import { parseContractJson } from './jsonValue';
import { NodeCardShell } from './NodeCardShell';

const INPUT_ACCENT_CLASS: string =
  'border-status-running/35 bg-status-running/12 text-status-running';

type InputModeTag = 'Text' | 'Json' | 'Workspace' | 'Asset' | 'Skip';

const INPUT_MEDIA_KINDS: readonly FlowInputMediaKind[] = [
  'Workspace',
  'Text',
  'Code',
  'Image',
  'Video',
];

const IMAGE_MIME_PRESETS: readonly string[] = [
  'image/png',
  'image/webp',
  'image/jpeg',
  'image/svg+xml',
];

const VIDEO_MIME_PRESETS: readonly string[] = [
  'video/mp4',
  'video/webm',
  'video/quicktime',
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

const INPUT_FIELD_CLASS: string =
  'w-full rounded-md border border-input bg-muted px-2.5 py-1.5 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring';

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

function inferInputMediaKind(node: FlowNode): FlowInputMediaKind {
  const explicit = node.ui_meta?.input_media_kind;
  if (explicit !== undefined && explicit !== null) {
    return explicit;
  }
  if (!('Input' in node.kind)) {
    return 'Text';
  }
  const value = node.kind.Input.value;
  if (value === 'Skip') {
    return 'Text';
  }
  if ('Workspace' in value) {
    return 'Workspace';
  }
  if ('Asset' in value) {
    if (value.Asset.kind === 'Video') {
      return 'Video';
    }
    if (value.Asset.kind === 'Code') {
      return 'Code';
    }
    return 'Image';
  }
  if ('Text' in value || 'Json' in value) {
    return 'Text';
  }
  return value satisfies never;
}

function renderMediaIcon(mediaKind: FlowInputMediaKind): ReactElement {
  switch (mediaKind) {
    case 'Workspace':
      return (
        <Icon name="git-branch"
          className="h-3.5 w-3.5 shrink-0 text-status-warning"
          aria-hidden="true"
        />
      );
    case 'Text':
      return (
        <Icon name="file-text"
          className="h-3.5 w-3.5 shrink-0 text-status-running"
          aria-hidden="true"
        />
      );
    case 'Code':
      return (
        <Icon name="code-2"
          className="h-3.5 w-3.5 shrink-0 text-status-accent"
          aria-hidden="true"
        />
      );
    case 'Image':
      return (
        <Icon name="image"
          className="h-3.5 w-3.5 shrink-0 text-status-success"
          aria-hidden="true"
        />
      );
    case 'Video':
      return (
        <Icon name="film"
          className="h-3.5 w-3.5 shrink-0 text-status-success"
          aria-hidden="true"
        />
      );
    default:
      return mediaKind satisfies never;
  }
}

function summarizeFlowValue(value: FlowValue): ValueSummary {
  if (value === 'Skip') {
    return {
      mode: 'Skip',
      tone: 'neutral',
      primary: translate(getLocale(), 'nodes.input.skip'),
    };
  }

  if ('Text' in value) {
    const trimmed = value.Text.trim();
    return {
      mode: 'Text',
      tone: 'info',
      primary: trimmed.length > 0 ? truncateText(trimmed, 96) : translate(getLocale(), 'nodes.input.emptyText'),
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
      primary:
        repoPath.length === 0
          ? translate(getLocale(), 'nodes.input.unsetRepo')
          : repoPath === '.'
            ? translate(getLocale(), 'nodes.input.projectFolder')
            : repoPath,
      secondary,
    };
  }

  if ('Asset' in value) {
    const filename = value.Asset.filename.trim();
    const mime = value.Asset.mime.trim();
    const hashPrefix = value.Asset.hash.trim().slice(0, 12);
    const metaParts: string[] = [value.Asset.kind];
    if (mime.length > 0) {
      metaParts.push(mime);
    }
    if (hashPrefix.length > 0) {
      metaParts.push(hashPrefix);
    }
    return {
      mode: 'Asset',
      tone: 'success',
      primary: filename.length > 0 ? filename : translate(getLocale(), 'nodes.input.unnamedAsset'),
      secondary: metaParts.join(' · '),
    };
  }

  return value satisfies never;
}

function renderModeIcon(mode: InputModeTag): ReactElement {
  switch (mode) {
    case 'Text':
      return (
        <Icon name="file-text"
          className="h-3.5 w-3.5 shrink-0 text-status-running"
          aria-hidden="true"
        />
      );
    case 'Json':
      return (
        <Icon name="braces"
          className="h-3.5 w-3.5 shrink-0 text-status-accent"
          aria-hidden="true"
        />
      );
    case 'Workspace':
      return (
        <Icon name="git-branch"
          className="h-3.5 w-3.5 shrink-0 text-status-warning"
          aria-hidden="true"
        />
      );
    case 'Asset':
      return (
        <Icon name="package"
          className="h-3.5 w-3.5 shrink-0 text-status-success"
          aria-hidden="true"
        />
      );
    case 'Skip':
      return (
        <Icon name="ban"
          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
      );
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

function createDefaultValueForMediaKind(
  mediaKind: FlowInputMediaKind,
  nodeId: NodeId,
  existingValue?: FlowValue,
): FlowValue {
  switch (mediaKind) {
    case 'Workspace':
      if (
        existingValue !== undefined &&
        existingValue !== 'Skip' &&
        'Workspace' in existingValue
      ) {
        return existingValue;
      }
      return {
        Workspace: {
          repo_root: '',
          commit_sha: 'HEAD',
          hidden_ref: 'HEAD',
          diff_asset: null,
        },
      };
    case 'Text':
      if (
        existingValue !== undefined &&
        existingValue !== 'Skip' &&
        'Text' in existingValue
      ) {
        return existingValue;
      }
      return { Text: 'Describe your task...' };
    case 'Code':
      if (
        existingValue !== undefined &&
        existingValue !== 'Skip' &&
        'Text' in existingValue
      ) {
        return existingValue;
      }
      return { Text: '// Paste code snippet or module path...' };
    case 'Image':
      return {
        Asset: {
          hash: '',
          kind: 'Image',
          mime: 'image/png',
          size_bytes: 0,
          filename: 'reference.png',
          producer_node: nodeId,
        },
      };
    case 'Video':
      return {
        Asset: {
          hash: '',
          kind: 'Video',
          mime: 'video/mp4',
          size_bytes: 0,
          filename: 'clip.mp4',
          producer_node: nodeId,
        },
      };
    default:
      return mediaKind satisfies never;
  }
}

function InputNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime, footerSlot } = props;
  const { t } = useI18n();
  const ports = inputNodePlugin.getPorts(node);

  if (!('Input' in node.kind)) {
    return (
      <NodeCardShell
        node={node}
        nodeId={node.id}
        title={node.label}
        kindLabel={t('nodes.slot.input')}
        kindBadgeTone="info"
        accentClass={INPUT_ACCENT_CLASS}
        icon={<Icon name="inbox" className="h-3 w-3" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
        widthClass="w-[204px]"
        minHeightClass="min-h-[80px]"
      >
        <p className="text-status-error">Mismatched node kind for Input plugin.</p>
      </NodeCardShell>
    );
  }

  const summary = summarizeFlowValue(node.kind.Input.value);
  const mediaKind = inferInputMediaKind(node);
  const showSeparateModePill = summary.mode !== mediaKind;
  const headerIcon =
    summary.mode === 'Json' || summary.mode === 'Skip'
      ? renderModeIcon(summary.mode)
      : renderMediaIcon(mediaKind);

  return (
    <NodeCardShell
      node={node}
      nodeId={node.id}
      title={node.label}
      kindLabel={t('nodes.slot.input')}
      kindBadgeTone="info"
      accentClass="border-border bg-secondary text-secondary-foreground"
      icon={headerIcon}
      selected={selected}
      runtime={runtime}
      inputs={ports.inputs}
      outputs={ports.outputs}
      widthClass="w-[204px]"
      minHeightClass="min-h-[76px]"
      footerSlot={footerSlot}
      headerRight={
        <span
          data-testid="input-node-media-badge"
          className="font-mono text-3xs font-medium leading-none text-muted-foreground"
        >
          {mediaKind}
        </span>
      }
    >
      <div className="space-y-0.5">
        <p
          data-testid={`input-preview-${node.id}`}
          className="line-clamp-1 font-mono text-3xs leading-4 text-card-foreground/85"
          title={summary.primary}
        >
          {summary.primary}
        </p>
        {summary.secondary !== undefined || showSeparateModePill ? (
          <div className="flex min-w-0 items-center gap-1.5 text-3xs leading-4 text-muted-foreground">
            {showSeparateModePill ? (
              <span
                data-testid={`input-value-mode-${node.id}`}
                className="shrink-0 font-mono text-secondary-foreground"
              >
                {summary.mode}
              </span>
            ) : (
              <span
                className="sr-only"
                data-testid={`input-value-mode-${node.id}`}
              >
                {summary.mode}
              </span>
            )}
            {summary.secondary !== undefined ? (
              <span
                data-testid={`input-preview-meta-${node.id}`}
                className="truncate font-mono text-muted-foreground"
                title={summary.secondary}
              >
                {summary.secondary}
              </span>
            ) : null}
          </div>
        ) : (
          <span
            className="sr-only"
            data-testid={`input-value-mode-${node.id}`}
          >
            {summary.mode}
          </span>
        )}
      </div>
    </NodeCardShell>
  );
}

function InputNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange } = props;
  const { t } = useI18n();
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
      <p className="text-xs text-status-error">
        Mismatched node kind for Input config editor.
      </p>
    );
  }

  const currentValue = inputKind.value;
  const currentMediaKind = inferInputMediaKind(node);

  function emitValueUpdate(
    nextValue: FlowValue,
    nextMediaKind: FlowInputMediaKind = currentMediaKind,
  ): void {
    const nextKind: NodeKind = { Input: { value: nextValue } };
    const nextPorts = createDefaultPortsForKind(nextKind);
    const nextUiMeta: FlowNodeUiMeta = {
      ...(node.ui_meta ?? {}),
      input_media_kind: nextMediaKind,
    };
    onChange({
      ...node,
      kind: nextKind,
      inputs: nextPorts.inputs,
      outputs: nextPorts.outputs,
      ui_meta: nextUiMeta,
    });
  }

  function handleMediaKindSelect(mediaKind: FlowInputMediaKind): void {
    if (
      mediaKind === currentMediaKind &&
      getInputModeTag(currentValue) !== 'Skip'
    ) {
      return;
    }
    const nextValue = createDefaultValueForMediaKind(
      mediaKind,
      node.id,
      currentValue,
    );
    setJsonError(null);
    emitValueUpdate(nextValue, mediaKind);
  }

  function renderValueEditor(value: FlowValue): ReactElement {
    if (value === 'Skip') {
      return (
        <p {...part('alert', { tone: 'neutral' })} className="rounded-md border border-border bg-muted px-3 py-2 text-xs text-muted-foreground">
          {t('nodes.input.skipHint')}
        </p>
      );
    }

    if ('Text' in value) {
      const isCode = currentMediaKind === 'Code';
      return (
        <div className="space-y-1.5">
          <label
            htmlFor={`input-text-${node.id}`}
            className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
          >
            {t(isCode ? 'nodes.input.codeSnippet' : 'nodes.input.textBrief')}
          </label>
          <textarea
            {...part('field', { size: 'md' })}
            id={`input-text-${node.id}`}
            rows={isCode ? 6 : 4}
            value={value.Text}
            onChange={(event) => {
              emitValueUpdate({ Text: event.target.value }, currentMediaKind);
            }}
            placeholder={
              isCode
                ? t('nodes.input.codePlaceholder')
                : t('nodes.input.textPlaceholder')
            }
            className="w-full rounded-md border border-input bg-muted px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
          />
        </div>
      );
    }

    if ('Json' in value) {
      return (
        <div className="space-y-1.5">
          <label
            htmlFor={`input-json-${node.id}`}
            className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
          >
            JSON Payload
          </label>
          <textarea
            {...part('field', { size: 'md', state: { invalid: jsonError !== null } })}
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
            className="w-full rounded-md border border-input bg-muted px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
          />
          {jsonError !== null ? (
            <p
              role="alert"
              data-testid={`input-json-error-${node.id}`}
              className="text-2xs text-status-error"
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
              className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.input.repoPath')}
            </label>
            <input
              {...part('field', { size: 'md' })}
              id={`input-workspace-repo-${node.id}`}
              type="text"
              value={workspace.repo_root}
              onChange={(event) => {
                emitValueUpdate(
                  {
                    Workspace: {
                      ...workspace,
                      repo_root: event.target.value,
                    },
                  },
                  'Workspace',
                );
              }}
              placeholder="/path/to/local/repo"
              className={INPUT_FIELD_CLASS}
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`input-workspace-ref-${node.id}`}
              className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.input.gitRef')}
            </label>
            <input
              {...part('field', { size: 'md' })}
              id={`input-workspace-ref-${node.id}`}
              type="text"
              value={workspace.hidden_ref}
              onChange={(event) => {
                emitValueUpdate(
                  {
                    Workspace: {
                      ...workspace,
                      hidden_ref: event.target.value,
                    },
                  },
                  'Workspace',
                );
              }}
              placeholder="main"
              className={INPUT_FIELD_CLASS}
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`input-workspace-sha-${node.id}`}
              className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.input.baseCommit')}
            </label>
            <input
              {...part('field', { size: 'md' })}
              id={`input-workspace-sha-${node.id}`}
              type="text"
              value={workspace.commit_sha}
              onChange={(event) => {
                emitValueUpdate(
                  {
                    Workspace: {
                      ...workspace,
                      commit_sha: event.target.value,
                    },
                  },
                  'Workspace',
                );
              }}
              placeholder="HEAD"
              className={INPUT_FIELD_CLASS}
            />
          </div>
        </div>
      );
    }

    if ('Asset' in value) {
      const asset = value.Asset;
      const mimeSuggestions =
        currentMediaKind === 'Video' ? VIDEO_MIME_PRESETS : IMAGE_MIME_PRESETS;
      return (
        <div className="space-y-3">
          <div className="space-y-1">
            <label
              htmlFor={`input-asset-filename-${node.id}`}
              className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t(currentMediaKind === 'Video'
                ? 'nodes.input.videoFilename'
                : currentMediaKind === 'Image'
                  ? 'nodes.input.imageFilename'
                  : 'nodes.input.filename')}
            </label>
            <input
              {...part('field', { size: 'md' })}
              id={`input-asset-filename-${node.id}`}
              type="text"
              value={asset.filename}
              onChange={(event) => {
                emitValueUpdate(
                  {
                    Asset: {
                      ...asset,
                      filename: event.target.value,
                    },
                  },
                  currentMediaKind,
                );
              }}
              placeholder={
                currentMediaKind === 'Video' ? 'clip.mp4' : 'reference.png'
              }
              className={INPUT_FIELD_CLASS}
            />
          </div>
          <div className="space-y-1.5">
            <label
              htmlFor={`input-asset-mime-${node.id}`}
              className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.input.mime')}
            </label>
            <input
              {...part('field', { size: 'md' })}
              id={`input-asset-mime-${node.id}`}
              type="text"
              value={asset.mime}
              onChange={(event) => {
                emitValueUpdate(
                  {
                    Asset: {
                      ...asset,
                      mime: event.target.value,
                    },
                  },
                  currentMediaKind,
                );
              }}
              placeholder={
                currentMediaKind === 'Video' ? 'video/mp4' : 'image/png'
              }
              className={INPUT_FIELD_CLASS}
            />
            <div className="flex flex-wrap gap-1">
              {mimeSuggestions.map((mime) => (
                <button
                  {...part('chip', { tone: asset.mime === mime ? 'accent' : 'neutral', state: { selected: asset.mime === mime } })}
                  key={mime}
                  type="button"
                  onClick={() => {
                    emitValueUpdate(
                      {
                        Asset: {
                          ...asset,
                          mime,
                        },
                      },
                      currentMediaKind,
                    );
                  }}
                  className={joinClassNames(
                    'rounded-sm border px-1.5 py-0.5 font-mono text-3xs transition-colors',
                    asset.mime === mime
                      ? 'border-primary bg-primary/12 text-primary'
                      : 'border-border bg-secondary text-muted-foreground hover:border-border-strong hover:text-foreground',
                  )}
                >
                  {mime}
                </button>
              ))}
            </div>
          </div>
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <label
                htmlFor={`input-asset-kind-${node.id}`}
                className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
              >
                {t('nodes.input.assetKind')}
              </label>
              <select
                {...part('field', { size: 'md' })}
                id={`input-asset-kind-${node.id}`}
                value={asset.kind}
                onChange={(event) => {
                  const nextAssetKind = parseAssetKind(event.target.value);
                  if (nextAssetKind !== null) {
                    emitValueUpdate(
                      {
                        Asset: {
                          ...asset,
                          kind: nextAssetKind,
                        },
                      },
                      nextAssetKind === 'Video'
                        ? 'Video'
                        : nextAssetKind === 'Image'
                          ? 'Image'
                          : currentMediaKind,
                    );
                  }
                }}
                className="w-full rounded-md border border-input bg-muted px-2 py-1.5 text-xs text-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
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
                className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
              >
                Size (bytes)
              </label>
              <input
                {...part('field', { size: 'md' })}
                id={`input-asset-size-${node.id}`}
                type="number"
                min={0}
                step={1}
                value={asset.size_bytes}
                onChange={(event) => {
                  const parsed = Number.parseInt(event.target.value, 10);
                  const nextSize =
                    Number.isFinite(parsed) && parsed >= 0 ? parsed : 0;
                  emitValueUpdate(
                    {
                      Asset: {
                        ...asset,
                        size_bytes: nextSize,
                      },
                    },
                    currentMediaKind,
                  );
                }}
                className={joinClassNames(INPUT_FIELD_CLASS, 'tabular-nums')}
              />
            </div>
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`input-asset-hash-${node.id}`}
              className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.input.hash')}
            </label>
            <input
              {...part('field', { size: 'md' })}
              id={`input-asset-hash-${node.id}`}
              type="text"
              value={asset.hash}
              onChange={(event) => {
                emitValueUpdate(
                  {
                    Asset: {
                      ...asset,
                      hash: event.target.value,
                    },
                  },
                  currentMediaKind,
                );
              }}
              placeholder={t('nodes.input.hashPlaceholder')}
              className={INPUT_FIELD_CLASS}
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
          className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
        >
          {t('nodes.nodeLabel')}
        </label>
        <input
          {...part('field', { size: 'md' })}
          id={`input-label-${node.id}`}
          type="text"
          value={node.label}
          onChange={(event) => {
            onChange({
              ...node,
              label: event.target.value,
            });
          }}
          className="w-full rounded-md border border-input bg-muted px-2.5 py-1.5 text-xs text-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
        />
      </div>

      <div className="space-y-1.5">
        <span className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground">
          {t('nodes.input.mediaType')}
        </span>
        <div className="flex flex-wrap gap-1.5">
          {INPUT_MEDIA_KINDS.map((mediaKind) => {
            const isSelected = currentMediaKind === mediaKind;
            return (
              <button
                {...part('chip', { tone: isSelected ? 'accent' : 'neutral', state: { pressed: isSelected } })}
                key={mediaKind}
                type="button"
                data-testid={`input-media-kind-${mediaKind}`}
                aria-pressed={isSelected}
                onClick={() => {
                  handleMediaKindSelect(mediaKind);
                }}
                className={joinClassNames(
                  'inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs font-medium transition-colors',
                  isSelected
                    ? 'border-primary bg-primary/12 text-primary'
                    : 'border-border bg-card text-muted-foreground hover:border-border-strong hover:text-foreground',
                )}
              >
                {renderMediaIcon(mediaKind)}
                <span>{mediaKind}</span>
              </button>
            );
          })}
        </div>
      </div>

      {renderValueEditor(currentValue)}
    </div>
  );
}

export const inputNodePlugin: NodePlugin = {
  kind: 'Input',
  get displayName(): string { return translate(getLocale(), 'nodes.slot.input'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.input'); },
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
