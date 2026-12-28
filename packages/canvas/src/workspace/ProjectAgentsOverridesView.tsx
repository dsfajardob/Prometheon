import { useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, DragEvent, ReactElement } from 'react';
import { assetFolderProblem, effectiveAssetPaths, outputPathProblem } from '@prometheon/contracts';
import type {
  AgentId, AgentOverride, AgentProfile, AssetFolder, ContextMode, EffortId, FieldProvenance,
  HarnessId, HarnessOverview, LibraryItemId, LibraryScannedItem, LinkedFolder, OverrideLayer,
  PluginListEntry, ProjectAgentOverrideRow, ProjectFlowView, ProjectId, ResolvedAgentSettings,
} from '@prometheon/contracts';
import {
  OverridesConflictError, createOverridesApiClient, createSpec002ApiClient, useLibraryStore, useOverridesStore,
  usePluginsStore, useProjectStore,
} from '@prometheon/domain';
import type { LibraryApiClient, OverridesApiClient, Spec002ApiClient } from '@prometheon/domain';
import { ModelControl, OutputPathField, formatOverrideLayerLabel } from '@prometheon/nodes';
import type { ModelControlChange } from '@prometheon/nodes';
import { Badge, Button, ErrorBanner, Icon, Input, PageContainer, PageHeader, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { CompactLibraryPanel } from '../library/CompactLibraryPanel';
import { resolveApiBaseUrl } from '../origin';
import { linkedFolderToInput } from './shared';

export interface ProjectAgentsOverridesViewProps {
  readonly projectId: ProjectId;
  readonly projectName?: string | undefined;
  readonly agents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly projectFlows?: readonly ProjectFlowView[] | undefined;
  readonly overridesClient?: OverridesApiClient | undefined;
  readonly libraryClient?: LibraryApiClient | undefined;
  readonly onOpenLibrary?: (() => void) | undefined;
  readonly showLibraryPanel?: boolean | undefined;
  readonly className?: string | undefined;
}

export interface ActivePluginGrants {
  readonly brainWrite: boolean;
  readonly knowledgeEnabled: boolean;
}

function pluginUsesGrant(entry: PluginListEntry, grant: string): boolean {
  if (entry.state !== 'on') return false;
  return (
    entry.trust_review.uses_grants.includes(grant) ||
    entry.manifest.permissions?.uses_grants?.includes(grant) === true
  );
}

/** Whether any currently enabled plugin declares each host grant. */
export function deriveActivePluginGrants(installed: readonly PluginListEntry[]): ActivePluginGrants {
  return {
    brainWrite: installed.some((entry) => pluginUsesGrant(entry, 'brain_write')),
    knowledgeEnabled: installed.some((entry) => pluginUsesGrant(entry, 'knowledge_enabled')),
  };
}

const ENV_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
const EMPTY_PATCH: AgentOverride = {};

function hasActivePatch(patch: AgentOverride): boolean {
  return Object.values(patch).some((v) => v !== undefined && v !== null && (!Array.isArray(v) || v.length > 0));
}

function getProvenance(
  resolved: ResolvedAgentSettings | undefined,
  field: string,
  layerVal: unknown,
  allVal: unknown,
  isArr = false,
): FieldProvenance {
  const fromServer = resolved?.provenance[field];
  if (fromServer !== undefined) return fromServer;
  const has = (v: unknown): boolean => v !== undefined && v !== null && (!isArr || (Array.isArray(v) && v.length > 0));
  if (has(layerVal)) return { layer: 'project', supported: true };
  if (has(allVal)) return { layer: 'project_all_agents', supported: true };
  return { layer: 'agent', supported: true };
}

function stripPatchKeys(patch: AgentOverride, keys: readonly (keyof AgentOverride)[]): AgentOverride {
  const next: AgentOverride = { ...patch };
  for (const k of keys) delete next[k];
  return next;
}

function readDraggedLibraryId(dt: DataTransfer | null): LibraryItemId | null {
  if (dt === null) return null;
  const id = (dt.getData('application/x-prometheon-library-item-id') || dt.getData('text/plain')).trim();
  return id.length > 0 ? id : null;
}

function getBaseRuntime(agent: AgentProfile, harnesses: readonly HarnessOverview[]): {
  readonly provider: HarnessId;
  readonly model: string | null;
  readonly effort: EffortId | null;
  readonly libraryIds: readonly LibraryItemId[];
} {
  switch (agent.runtime.runtime_kind) {
    case 'cli_harness':
      return {
        provider: agent.runtime.provider,
        model: agent.runtime.model.trim().length > 0 ? agent.runtime.model : null,
        effort: agent.runtime.effort ?? null,
        libraryIds: agent.runtime.tools.library_item_ids,
      };
    case 'custom_program':
      return { provider: harnesses[0]?.descriptor.harness_id ?? 'ClaudeCode', model: null, effort: null, libraryIds: [] };
    default:
      return agent.runtime satisfies never;
  }
}

function fallbackLibItem(id: LibraryItemId): LibraryScannedItem {
  return {
    id, source_id: 'unknown', kind: 'Skill', name: id, description: '',
    rel_path: id, env_names: [], warnings: [], enabled: true, usage_count: 0, cli_support: [], content_preview: null,
  };
}

function resolveLibraryChips(
  baseIds: readonly LibraryItemId[],
  allPatch: AgentOverride,
  patch: AgentOverride,
  resolved: ResolvedAgentSettings | undefined,
  libMap: ReadonlyMap<LibraryItemId, LibraryScannedItem>,
): {
  readonly attached: readonly { readonly item: LibraryScannedItem; readonly layer: OverrideLayer }[];
  readonly removed: readonly LibraryScannedItem[];
  readonly inheritedSet: ReadonlySet<LibraryItemId>;
} {
  const allAdded = new Set(allPatch.items_added ?? []);
  const baseSet = new Set(baseIds);
  const removedIds = patch.items_removed ?? [];
  const removedSet = new Set(removedIds);
  const addedSet = new Set(patch.items_added ?? []);
  const inheritedSet = new Set<LibraryItemId>([...baseIds, ...allAdded]);
  const activeIds = (resolved !== undefined
    ? resolved.library_item_ids
    : [...new Set<LibraryItemId>([...inheritedSet, ...(patch.items_added ?? [])])]
  ).filter((id) => !removedSet.has(id));
  const get = (id: LibraryItemId): LibraryScannedItem => libMap.get(id) ?? fallbackLibItem(id);
  return {
    attached: activeIds.map((id) => ({
      item: get(id),
      layer: addedSet.has(id) && !inheritedSet.has(id) ? 'project' : allAdded.has(id) && !baseSet.has(id) ? 'project_all_agents' : 'agent',
    })),
    removed: removedIds.map(get),
    inheritedSet,
  };
}

function ProvenanceMeta(props: {
  readonly layer: OverrideLayer;
  readonly boundLayer: OverrideLayer;
  readonly resetTestId: string;
  readonly badgeTestId?: string | undefined;
  readonly onReset: () => void;
}): ReactElement {
  const { layer, boundLayer, resetTestId, badgeTestId, onReset } = props;
  const { t } = useI18n();
  return (
    <div className="flex items-center gap-1.5">
      <Badge variant="outline" testId={badgeTestId}>{formatOverrideLayerLabel(layer)}</Badge>
      {layer === boundLayer ? (
        <Button variant="link" size="xs" testId={resetTestId} onClick={onReset} className="h-auto px-0 py-0 text-2xs">
          <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" />
          <span>{t('ui.setting.reset')}</span>
        </Button>
      ) : null}
    </div>
  );
}

/** `ov` with its output path set to `next`, or left out when `next` is null; null when nothing is left. */
export function withOutputPath(ov: AgentOverride | null | undefined, next: AssetFolder | null): AgentOverride | null {
  const out: AgentOverride = { ...ov };
  if (next === null) delete out.asset_output_path;
  else out.asset_output_path = next;
  return Object.values(out).some((v) => v !== undefined && v !== null) ? out : null;
}

export interface AssetOutputPathOverrideProps {
  /** The field's id; the block's test ids start with it. */
  readonly id: string;
  /** Nothing shows unless this agent is an asset worker. */
  readonly agent: AgentProfile | undefined;
  /** The layer this place writes. */
  readonly boundLayer: OverrideLayer;
  readonly flowNode?: AgentOverride | null | undefined;
  /** The project's two layers come from the overrides store when it holds them. */
  readonly projectId?: ProjectId | undefined;
  readonly session?: AgentOverride | null | undefined;
  /** The folders the files may go to (the project's when left out): the primary output one, else the only one, gives the asset paths. */
  readonly folders?: readonly LinkedFolder[] | undefined;
  readonly folderClient?: Spec002ApiClient | undefined;
  readonly className?: string | undefined;
  /** The new path of `boundLayer`, or null to go back to the one below. */
  readonly onChange: (next: AssetFolder | null) => void;
}

/** An asset worker's output path in one place: the path a run would use, the layer it comes from, a field to replace it and a way back. */
export function AssetOutputPathOverride(props: AssetOutputPathOverrideProps): ReactElement | null {
  const { id, agent, boundLayer, flowNode, projectId, session, folders, folderClient, className, onChange } = props;
  const project = useOverridesStore((s) => (projectId !== undefined ? s.byProjectId[projectId] : undefined));
  const projectFolders = useProjectStore((s) => s.projects.find((p) => p.id === projectId)?.linked_folders);
  const worker = agent?.runtime.runtime_kind === 'cli_harness' ? agent.runtime.asset_worker : null;
  // The highest layer that sets a path wins, as the daemon's `resolve_output_path` decides.
  const layers: readonly (readonly [OverrideLayer, AssetFolder | null | undefined])[] = [
    ['flow_node', flowNode?.asset_output_path],
    ['project_all_agents', project?.all_agents?.override_patch.asset_output_path],
    ['project', project?.agent_overrides.find((row) => row.agent_id === agent?.id)?.override_patch.asset_output_path],
    ['session', session?.asset_output_path],
  ];
  let used: { readonly layer: OverrideLayer; readonly path: AssetFolder } = { layer: 'agent', path: worker?.output_path ?? '' };
  for (const [layer, path] of layers) if (path != null) used = { layer, path };
  const [seen, setSeen] = useState<AssetFolder>(used.path);
  const [draft, setDraft] = useState<AssetFolder>(used.path);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  if (seen !== used.path) {
    setSeen(used.path);
    setDraft(used.path);
  }
  if (worker == null) return null;

  const pool = folders ?? projectFolders ?? [];
  const folder = pool.find((f) => f.is_primary_output) ?? (pool.length === 1 ? pool[0] : undefined);
  const assetPaths = folder !== undefined ? effectiveAssetPaths(folder.asset_rules) : undefined;
  const commit = (next: AssetFolder): void => {
    if (next !== used.path && assetFolderProblem(next) === null && outputPathProblem(next) === null) onChange(next);
  };
  const addAssetPath = folder !== undefined && assetPaths !== undefined && projectId !== undefined
    ? (pattern: string): void => {
        void useProjectStore.getState().updateLinkedFolder(folderClient ?? createSpec002ApiClient(resolveApiBaseUrl()), projectId, folder.id, {
          ...linkedFolderToInput(folder), asset_rules: { ...folder.asset_rules, asset_paths: [...assetPaths, pattern] },
        });
      }
    : undefined;

  // A typed path is kept when the field is left or Enter is pressed; a name put in while it is not focused, at once.
  return (
    <div
      ref={wrapRef} data-testid={`${id}-block`} className={cn('relative', className)}
      onBlur={(e): void => { if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) commit(draft); }}
      onKeyDown={(e): void => { if (e.key === 'Enter' && e.target instanceof HTMLInputElement) { e.preventDefault(); commit(draft); } }}
    >
      <div className="absolute right-0 top-0">
        <ProvenanceMeta layer={used.layer} boundLayer={boundLayer} badgeTestId={`${id}-layer`} resetTestId={`${id}-reset`} onReset={(): void => { onChange(null); }} />
      </div>
      <OutputPathField
        id={id} label={translate(getLocale(), 'assetWorker.saveIn')} value={draft} assetPaths={assetPaths} onAddAssetPath={addAssetPath} exampleWay={worker.ways[0]}
        onChange={(next): void => { setDraft(next); if (wrapRef.current?.contains(document.activeElement) !== true) commit(next); }}
      />
    </div>
  );
}

interface SharedFieldControlsProps {
  readonly targetKey: string;
  readonly boundLayer: OverrideLayer;
  readonly contextMode: ContextMode;
  readonly contextProvenance: FieldProvenance;
  readonly envNames: readonly string[];
  readonly envProvenance: FieldProvenance;
  readonly attachedItems: readonly { readonly item: LibraryScannedItem; readonly layer: OverrideLayer }[];
  readonly removedItems: readonly LibraryScannedItem[];
  readonly pickedItem: LibraryScannedItem | null;
  readonly onChangeContextMode: (next: ContextMode) => void;
  readonly onResetContextMode: () => void;
  readonly onChangeEnvNames: (next: readonly string[]) => void;
  readonly onResetEnvNames: () => void;
  readonly onAttachLibraryItem: (itemId: LibraryItemId) => void;
  readonly onDetachLibraryItem: (itemId: LibraryItemId) => void;
  readonly onRestoreLibraryItem?: ((itemId: LibraryItemId) => void) | undefined;
  readonly showBrainWriteGrant: boolean;
  readonly showKnowledgeGrant: boolean;
  readonly brainWrite: boolean;
  readonly brainWriteProvenance: FieldProvenance;
  readonly onChangeBrainWrite: (next: boolean) => void;
  readonly onResetBrainWrite: () => void;
  readonly knowledgeEnabled: boolean;
  readonly knowledgeProvenance: FieldProvenance;
  readonly onChangeKnowledgeEnabled: (next: boolean) => void;
  readonly onResetKnowledgeEnabled: () => void;
}

function SharedFieldControls(props: SharedFieldControlsProps): ReactElement {
  const {
    targetKey, boundLayer, contextMode, contextProvenance, envNames, envProvenance,
    attachedItems, removedItems, pickedItem, onChangeContextMode, onResetContextMode,
    onChangeEnvNames, onResetEnvNames, onAttachLibraryItem, onDetachLibraryItem, onRestoreLibraryItem,
    showBrainWriteGrant, showKnowledgeGrant, brainWrite, brainWriteProvenance,
    onChangeBrainWrite, onResetBrainWrite, knowledgeEnabled, knowledgeProvenance,
    onChangeKnowledgeEnabled, onResetKnowledgeEnabled,
  } = props;
  const [envDraft, setEnvDraft] = useState<string>('');
  const [envError, setEnvError] = useState<string | null>(null);
  const { t } = useI18n();

  function addEnvName(): void {
    const trimmed = envDraft.trim();
    if (trimmed.length === 0) return;
    if (trimmed.includes('=') || !ENV_NAME_RE.test(trimmed)) {
      setEnvError(translate(getLocale(), 'projectOverrides.envInvalid'));
      return;
    }
    setEnvError(null);
    setEnvDraft('');
    if (!envNames.includes(trimmed)) onChangeEnvNames([...envNames, trimmed]);
  }

  const canAttach = pickedItem !== null && !attachedItems.some((e) => e.item.id === pickedItem.id);

  return (
    <div className="grid gap-3 pt-1 md:grid-cols-2">
      <div className="flex flex-col gap-1">
        <div className="flex items-center justify-between gap-2">
          <label htmlFor={`override-context-${targetKey}`} className="text-2xs font-medium text-muted-foreground">{t('agentForm.contextMode')}</label>
          <ProvenanceMeta
            layer={contextProvenance.layer} boundLayer={boundLayer}
            badgeTestId={`override-context-provenance-${targetKey}`} resetTestId={`override-context-reset-${targetKey}`}
            onReset={onResetContextMode}
          />
        </div>
        <select
          {...part('field')}
          id={`override-context-${targetKey}`} data-testid={`override-context-select-${targetKey}`} value={contextMode}
          onChange={(e: ChangeEvent<HTMLSelectElement>): void => { onChangeContextMode(e.currentTarget.value === 'resume' ? 'resume' : 'fresh'); }}
          className={cn(
            'h-8 rounded-md border border-input bg-field px-2.5 text-xs focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25',
            contextProvenance.layer !== boundLayer ? 'text-muted-foreground' : 'text-foreground',
          )}
        >
          <option value="fresh">{t('agentForm.fresh')}</option>
          <option value="resume">{t('agentForm.resume')}</option>
        </select>
      </div>

      <div className="flex flex-col gap-1">
        <div className="flex items-center justify-between gap-2">
          <span className="text-2xs font-medium text-muted-foreground">{t('agentDialogs.env.label')}</span>
          <ProvenanceMeta
            layer={envProvenance.layer} boundLayer={boundLayer}
            badgeTestId={`override-env-provenance-${targetKey}`} resetTestId={`override-env-reset-${targetKey}`}
            onReset={onResetEnvNames}
          />
        </div>
        <div className="flex items-center gap-1.5">
          <Input
            type="text" value={envDraft} placeholder="ENV_VAR_NAME" ariaLabel={t('projectOverrides.envAdd', { target: targetKey })}
            testId={`override-env-input-${targetKey}`} className="h-8 font-mono text-xs"
            onChange={(e): void => { setEnvDraft(e.currentTarget.value); if (envError !== null) setEnvError(null); }}
            onKeyDown={(e): void => { if (e.key === 'Enter') { e.preventDefault(); addEnvName(); } }}
          />
          <Button variant="secondary" size="sm" testId={`override-env-add-${targetKey}`} onClick={addEnvName}><span>{t('agentDialogs.env.add')}</span></Button>
        </div>
        {envError !== null ? <p className="text-2xs text-destructive">{envError}</p> : null}
        {envNames.length > 0 ? (
          <div className="flex flex-wrap gap-1 pt-0.5">
            {envNames.map((name) => (
              <span key={name} {...part('chip')} className="inline-flex items-center gap-1 rounded-sm border border-border bg-muted/60 px-1.5 py-0.5 font-mono text-2xs text-foreground">
                <span>{name}</span>
                <button {...part('button', { variant: 'ghost', size: 'icon-sm' })} type="button" aria-label={t('agentDialogs.env.remove', { name })} onClick={(): void => { onChangeEnvNames(envNames.filter((n) => n !== name)); }} className="inline-flex h-3.5 w-3.5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground hover:text-foreground">
                  <Icon name="x" className="h-2.5 w-2.5" aria-hidden="true" />
                </button>
              </span>
            ))}
          </div>
        ) : null}
      </div>

      {showBrainWriteGrant ? (
        <div {...part('well')} className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/30 px-2.5 py-2">
          <label htmlFor={`override-brain-write-${targetKey}`} className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
            <input
              {...part('checkbox')}
              id={`override-brain-write-${targetKey}`} type="checkbox" data-testid={`override-brain-write-toggle-${targetKey}`}
              checked={brainWrite} onChange={(e): void => { onChangeBrainWrite(e.currentTarget.checked); }} className="h-3.5 w-3.5 accent-primary"
            />
            <span className="font-medium">{t('agentForm.brainWrite')}</span>
          </label>
          <ProvenanceMeta
            layer={brainWriteProvenance.layer} boundLayer={boundLayer}
            badgeTestId={`override-brain-write-provenance-${targetKey}`} resetTestId={`override-brain-write-reset-${targetKey}`}
            onReset={onResetBrainWrite}
          />
        </div>
      ) : null}

      {showKnowledgeGrant ? (
        <div {...part('well')} className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/30 px-2.5 py-2">
          <label htmlFor={`override-knowledge-enabled-${targetKey}`} className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
            <input
              {...part('checkbox')}
              id={`override-knowledge-enabled-${targetKey}`} type="checkbox" data-testid={`override-knowledge-enabled-toggle-${targetKey}`}
              checked={knowledgeEnabled} onChange={(e): void => { onChangeKnowledgeEnabled(e.currentTarget.checked); }} className="h-3.5 w-3.5 accent-primary"
            />
            <span className="font-medium">{t('agentForm.knowledge')}</span>
          </label>
          <ProvenanceMeta
            layer={knowledgeProvenance.layer} boundLayer={boundLayer}
            badgeTestId={`override-knowledge-enabled-provenance-${targetKey}`} resetTestId={`override-knowledge-enabled-reset-${targetKey}`}
            onReset={onResetKnowledgeEnabled}
          />
        </div>
      ) : null}

      <div className="flex flex-wrap items-center gap-1.5 md:col-span-2" data-testid={`override-library-row-${targetKey}`}>
        {attachedItems.map(({ item, layer }) => (
          <span key={item.id} {...part('chip')} data-testid={`override-lib-chip-${targetKey}-${item.id}`} className="inline-flex items-center gap-1 rounded-sm border border-border bg-muted/70 px-1.5 py-0.5 text-2xs font-medium text-foreground">
            <span className="max-w-36 truncate">{item.name}</span>
            <span className="text-3xs text-muted-foreground">{formatOverrideLayerLabel(layer)}</span>
            <button
              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
              type="button" aria-label={t('agentCard.detach', { name: item.name })} data-testid={`override-lib-detach-${targetKey}-${item.id}`}
              onClick={(): void => { onDetachLibraryItem(item.id); }}
              className="inline-flex h-3.5 w-3.5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground hover:bg-accent hover:text-foreground"
            >
              <Icon name="x" className="h-2.5 w-2.5" aria-hidden="true" />
            </button>
          </span>
        ))}
        {removedItems.map((item) => (
          <span key={`removed-${item.id}`} {...part('chip')} data-testid={`override-lib-removed-chip-${targetKey}-${item.id}`} className="inline-flex items-center gap-1 rounded-sm border border-border/70 bg-muted/40 px-1.5 py-0.5 text-2xs text-muted-foreground line-through opacity-75">
            <span className="max-w-36 truncate">{item.name}</span>
            {onRestoreLibraryItem !== undefined ? (
              <button {...part('link')} type="button" aria-label={t('agentCard.restore', { name: item.name })} data-testid={`override-lib-restore-${targetKey}-${item.id}`} onClick={(): void => { onRestoreLibraryItem(item.id); }} className="ml-0.5 cursor-pointer font-medium text-primary no-underline hover:underline">
                {t('flows.deleted.restore')}
              </button>
            ) : null}
          </span>
        ))}
        {canAttach && pickedItem !== null ? (
          <Button variant="secondary" size="sm" testId={`override-attach-picked-${targetKey}`} onClick={(): void => { onAttachLibraryItem(pickedItem.id); }} className="h-6 px-2 text-2xs">
            <Icon name="plus" className="h-3 w-3 shrink-0" aria-hidden="true" />
            <span>{t('agentCard.attachNamed', { name: pickedItem.name })}</span>
          </Button>
        ) : null}
      </div>
    </div>
  );
}

export function ProjectAgentsOverridesView(props: ProjectAgentsOverridesViewProps): ReactElement {
  const {
    projectId, projectName, agents, harnesses, projectFlows = [],
    overridesClient, libraryClient, onOpenLibrary, showLibraryPanel = true, className,
  } = props;
  const { t } = useI18n();
  const apiBaseUrl = resolveApiBaseUrl();
  const resolvedClient = useMemo<OverridesApiClient>(
    () => overridesClient ?? createOverridesApiClient(apiBaseUrl),
    [apiBaseUrl, overridesClient],
  );
  const overridesResponse = useOverridesStore((s) => s.byProjectId[projectId]);
  const error = useOverridesStore((s) => s.error);
  const conflictMessage = useOverridesStore((s) => s.conflictMessage);
  const libraryItems = useLibraryStore((s) => s.items);
  const pickedItemId = useLibraryStore((s) => s.pickedItemId);
  const setPickedItemId = useLibraryStore((s) => s.setPickedItemId);
  const installedPlugins = usePluginsStore((s) => s.installed);
  const activeGrants = useMemo(() => deriveActivePluginGrants(installedPlugins), [installedPlugins]);
  const [showOtherAgents, setShowOtherAgents] = useState<boolean>(false);
  const [dropTargetKey, setDropTargetKey] = useState<string | null>(null);

  useEffect(() => {
    void useOverridesStore.getState().loadProjectOverrides(resolvedClient, projectId);
  }, [projectId, resolvedClient]);

  useEffect(() => {
    if (libraryClient !== undefined) void useLibraryStore.getState().refreshLibrary(libraryClient, projectId);
  }, [libraryClient, projectId]);

  const enabledLibraryItems = useMemo(() => libraryItems.filter((i) => i.enabled), [libraryItems]);
  const libraryMap = useMemo(() => new Map(libraryItems.map((i) => [i.id, i])), [libraryItems]);
  const pickedItem = useMemo(
    () => (pickedItemId === null ? null : (enabledLibraryItems.find((i) => i.id === pickedItemId) ?? null)),
    [enabledLibraryItems, pickedItemId],
  );
  const allAgentsRow = overridesResponse?.all_agents ?? null;
  const allAgentsPatch = allAgentsRow?.override_patch ?? EMPTY_PATCH;
  const rowByAgentId = useMemo(() => {
    const map = new Map<AgentId, ProjectAgentOverrideRow>();
    for (const row of overridesResponse?.agent_overrides ?? []) {
      if (row.agent_id !== undefined && row.agent_id !== null) map.set(row.agent_id, row);
    }
    return map;
  }, [overridesResponse]);
  const resolvedByAgentId = useMemo(
    () => new Map((overridesResponse?.resolved_agents ?? []).map((entry) => [entry.agent_id, entry])),
    [overridesResponse],
  );

  const { relevantAgents, otherAgents } = useMemo(() => {
    const assigned = new Set<AgentId>();
    for (const flow of projectFlows) {
      for (const id of Object.values(flow.binding.slot_assignments)) assigned.add(id);
      for (const slot of flow.slot_readiness) {
        if (slot.agent_id !== undefined && slot.agent_id !== null) assigned.add(slot.agent_id);
      }
    }
    const relevant: AgentProfile[] = [];
    const other: AgentProfile[] = [];
    for (const agent of agents) {
      const row = rowByAgentId.get(agent.id);
      if (assigned.has(agent.id) || agent.project_id === projectId || (row !== undefined && hasActivePatch(row.override_patch))) {
        relevant.push(agent);
      } else if (agent.ui_meta?.archived !== true) {
        other.push(agent);
      }
    }
    return { relevantAgents: relevant, otherAgents: other };
  }, [agents, projectFlows, projectId, rowByAgentId]);

  const savePatch = (agentId: AgentId | null, patch: AgentOverride): Promise<unknown> =>
    useOverridesStore.getState().saveAgentOverridePatch(resolvedClient, projectId, agentId, patch);
  const resetRow = (agentId: AgentId | null): Promise<unknown> =>
    useOverridesStore.getState().resetAgentOverride(resolvedClient, projectId, agentId);

  async function resetFields(agentId: AgentId | null, row: ProjectAgentOverrideRow | null | undefined, keys: readonly (keyof AgentOverride)[]): Promise<void> {
    const stripped = stripPatchKeys(row?.override_patch ?? EMPTY_PATCH, keys);
    if (!hasActivePatch(stripped)) { await resetRow(agentId); return; }
    useOverridesStore.setState({ loading: true, error: null, conflictMessage: null });
    try {
      const res = await resolvedClient.upsertProjectAgentOverrides(projectId, {
        updates: [{ agent_id: agentId, override_patch: stripped, ...(row != null ? { expected_revision: row.revision } : {}), replace: true }],
      });
      useOverridesStore.setState((s) => ({ byProjectId: { ...s.byProjectId, [projectId]: res }, loading: false }));
    } catch (err: unknown) {
      useOverridesStore.setState(
        err instanceof OverridesConflictError
          ? { loading: false, conflictMessage: err.detail }
          : { loading: false, error: err instanceof Error ? err.message : translate(getLocale(), 'projectOverrides.resetFailed') },
      );
    }
  }

  function handleAttachAll(itemId: LibraryItemId): void {
    const existing = allAgentsPatch.items_added ?? [];
    if (!existing.includes(itemId)) void savePatch(null, { items_added: [...existing, itemId] });
  }

  function handleAttachAgent(agentId: AgentId, itemId: LibraryItemId): void {
    const patch = rowByAgentId.get(agentId)?.override_patch ?? EMPTY_PATCH;
    const added = patch.items_added ?? [];
    const removed = patch.items_removed ?? [];
    const nextPatch: AgentOverride = {
      ...(!added.includes(itemId) ? { items_added: [...added, itemId] } : {}),
      ...(removed.includes(itemId) ? { items_removed: removed.filter((id) => id !== itemId) } : {}),
    };
    if (hasActivePatch(nextPatch) || removed.includes(itemId)) void savePatch(agentId, nextPatch);
  }

  function handleDetachAgent(agentId: AgentId, itemId: LibraryItemId, inheritedSet: ReadonlySet<LibraryItemId>): void {
    const patch = rowByAgentId.get(agentId)?.override_patch ?? EMPTY_PATCH;
    const added = patch.items_added ?? [];
    const removed = patch.items_removed ?? [];
    const nextPatch: AgentOverride = {
      ...(added.includes(itemId) ? { items_added: added.filter((id) => id !== itemId) } : {}),
      ...(inheritedSet.has(itemId) && !removed.includes(itemId) ? { items_removed: [...removed, itemId] } : {}),
    };
    void savePatch(agentId, nextPatch);
  }

  function makeDropProps(targetKey: string, onAttach: (id: LibraryItemId) => void): {
    readonly onDragOver: (e: DragEvent<HTMLElement>) => void;
    readonly onDragLeave: (e: DragEvent<HTMLElement>) => void;
    readonly onDrop: (e: DragEvent<HTMLElement>) => void;
  } {
    return {
      onDragOver: (e): void => { e.preventDefault(); if (e.dataTransfer !== null) e.dataTransfer.dropEffect = 'copy'; if (dropTargetKey !== targetKey) setDropTargetKey(targetKey); },
      onDragLeave: (e): void => { if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) && dropTargetKey === targetKey) setDropTargetKey(null); },
      onDrop: (e): void => { e.preventDefault(); setDropTargetKey(null); const id = readDraggedLibraryId(e.dataTransfer); if (id !== null) onAttach(id); },
    };
  }

  function renderAgentRow(agent: AgentProfile): ReactElement {
    const row = rowByAgentId.get(agent.id);
    const patch = row?.override_patch ?? EMPTY_PATCH;
    const resolved = resolvedByAgentId.get(agent.id);
    const base = getBaseRuntime(agent, harnesses);
    const provider = resolved?.provider ?? patch.provider ?? allAgentsPatch.provider ?? base.provider;
    const model = (resolved !== undefined ? resolved.model : (patch.model ?? allAgentsPatch.model ?? base.model)) ?? null;
    const effort = (resolved !== undefined ? resolved.effort : (patch.effort ?? allAgentsPatch.effort ?? base.effort)) ?? null;
    const modelProv = getProvenance(resolved, 'model', patch.model, allAgentsPatch.model);
    const effortProv = getProvenance(resolved, 'effort', patch.effort, allAgentsPatch.effort);
    const contextProv = getProvenance(resolved, 'context_mode', patch.context_mode, allAgentsPatch.context_mode);
    const envProv = getProvenance(resolved, 'env_names', patch.env_names, allAgentsPatch.env_names, true);
    const enabledProv = getProvenance(resolved, 'enabled', patch.enabled, allAgentsPatch.enabled);
    const brainWriteProv = getProvenance(resolved, 'brain_write', patch.brain_write, allAgentsPatch.brain_write);
    const knowledgeProv = getProvenance(resolved, 'knowledge_enabled', patch.knowledge_enabled, allAgentsPatch.knowledge_enabled);
    const effectiveEnabled = resolved?.enabled ?? patch.enabled ?? allAgentsPatch.enabled ?? true;
    const effectiveBrainWrite =
      patch.brain_write ?? allAgentsPatch.brain_write ?? (brainWriteProv.layer !== 'agent' ? resolved?.brain_write : undefined) ?? agent.ui_meta?.brain_write ?? false;
    const effectiveKnowledgeEnabled =
      patch.knowledge_enabled ?? allAgentsPatch.knowledge_enabled ?? (knowledgeProv.layer !== 'agent' ? resolved?.knowledge_enabled : undefined) ?? true;
    const { attached, removed, inheritedSet } = resolveLibraryChips(base.libraryIds, allAgentsPatch, patch, resolved, libraryMap);
    const unsupported = Object.entries(resolved?.provenance ?? {}).filter(([, p]) => !p.supported && p.unsupported_reason != null);

    return (
      <article
        key={agent.id} {...part('card', { state: dropTargetKey === agent.id ? 'attention' : undefined })} data-testid={`project-override-row-${agent.id}`}
        {...makeDropProps(agent.id, (id) => handleAttachAgent(agent.id, id))}
        className={cn('flex flex-col gap-3 rounded-lg border bg-card p-4 text-card-foreground shadow-card transition-colors', dropTargetKey === agent.id ? 'border-primary ring-2 ring-primary/25' : 'border-border')}
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2">
            <h3 className="truncate text-sm font-semibold text-foreground">{agent.name}</h3>
            <span className="truncate text-xs text-muted-foreground">{agent.role}</span>
            <Badge tone="neutral">{agent.project_id === projectId ? t('modelControl.layer.project') : t('projectOverrides.global')}</Badge>
            {resolved?.runnable === false ? <Badge tone="warning" title={resolved.not_runnable_reason ?? t('projectOverrides.notRunnable')}>{t('projectOverrides.notRunnable')}</Badge> : null}
          </div>
          <div className="flex flex-wrap items-center gap-2.5">
            <div className="flex items-center gap-1.5">
              <button
                {...part('switch', { state: effectiveEnabled ? 'checked' : undefined })}
                type="button" role="switch" aria-checked={effectiveEnabled} data-testid={`override-enabled-toggle-${agent.id}`}
                onClick={(): void => { void savePatch(agent.id, { enabled: !effectiveEnabled }); }}
                className={cn('inline-flex h-7 cursor-pointer items-center rounded-md border px-2.5 text-xs font-medium transition-colors', effectiveEnabled ? 'border-status-success/40 bg-status-success/10 text-foreground' : 'border-border bg-muted text-muted-foreground')}
              >
                <span>{effectiveEnabled ? t('library.enabled') : t('nodes.disabled')}</span>
              </button>
              <ProvenanceMeta layer={enabledProv.layer} boundLayer="project" badgeTestId={`override-enabled-provenance-${agent.id}`} resetTestId={`override-enabled-reset-${agent.id}`} onReset={(): void => { void resetFields(agent.id, row, ['enabled']); }} />
            </div>
            {hasActivePatch(patch) ? (
              <Button variant="ghost" size="xs" testId={`override-reset-row-${agent.id}`} onClick={(): void => { void resetRow(agent.id); }}>
                <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{t('projectOverrides.resetAll')}</span>
              </Button>
            ) : null}
          </div>
        </div>

        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-2xs font-medium text-muted-foreground">{t('nodes.agent.modelEffort')}</span>
            {modelProv.layer === 'project' || effortProv.layer === 'project' ? (
              <Badge variant="outline" testId={`override-model-layer-${agent.id}`}>{formatOverrideLayerLabel('project')}</Badge>
            ) : null}
          </div>
          <ModelControl
            boundLayer="project" allowProviderChange={true} provider={provider} model={model} effort={effort}
            modelProvenance={modelProv} effortProvenance={effortProv} harnesses={harnesses} agentLabel={agent.name}
            providerTestId={`override-provider-${agent.id}`} modelTestId={`override-model-${agent.id}`}
            effortTestId={`override-effort-${agent.id}`} resetTestId={`override-model-reset-${agent.id}`}
            onChange={(next: ModelControlChange): void => {
              void savePatch(agent.id, { ...(next.provider !== provider || patch.provider != null ? { provider: next.provider } : {}), model: next.model, effort: next.effort });
            }}
            onReset={(): void => { void resetFields(agent.id, row, ['provider', 'model', 'effort']); }}
          />
          {unsupported.length > 0 ? (
            <div className="flex flex-wrap gap-1.5 pt-0.5">
              {unsupported.map(([field, p]) => (
                <span key={field} data-testid={`override-unsupported-${agent.id}-${field}`} title={p.unsupported_reason ?? undefined} className="inline-flex items-center rounded-sm border border-status-warning/40 bg-status-warning/10 px-1.5 py-0.5 text-2xs text-foreground">
                  {p.unsupported_reason}
                </span>
              ))}
            </div>
          ) : null}
        </div>

        <SharedFieldControls
          targetKey={agent.id} boundLayer="project"
          contextMode={resolved?.context_mode ?? patch.context_mode ?? allAgentsPatch.context_mode ?? 'fresh'}
          contextProvenance={contextProv} envNames={resolved?.env_names ?? patch.env_names ?? allAgentsPatch.env_names ?? []}
          envProvenance={envProv} attachedItems={attached} removedItems={removed} pickedItem={pickedItem}
          onChangeContextMode={(next): void => { void savePatch(agent.id, { context_mode: next }); }}
          onResetContextMode={(): void => { void resetFields(agent.id, row, ['context_mode']); }}
          onChangeEnvNames={(next): void => { void savePatch(agent.id, { env_names: [...next] }); }}
          onResetEnvNames={(): void => { void resetFields(agent.id, row, ['env_names']); }}
          onAttachLibraryItem={(id): void => { handleAttachAgent(agent.id, id); }}
          onDetachLibraryItem={(id): void => { handleDetachAgent(agent.id, id, inheritedSet); }}
          onRestoreLibraryItem={(id): void => { void savePatch(agent.id, { items_removed: (patch.items_removed ?? []).filter((x) => x !== id) }); }}
          showBrainWriteGrant={activeGrants.brainWrite} showKnowledgeGrant={activeGrants.knowledgeEnabled}
          brainWrite={effectiveBrainWrite} brainWriteProvenance={brainWriteProv}
          onChangeBrainWrite={(next): void => { void savePatch(agent.id, { brain_write: next }); }}
          onResetBrainWrite={(): void => { void resetFields(agent.id, row, ['brain_write']); }}
          knowledgeEnabled={effectiveKnowledgeEnabled} knowledgeProvenance={knowledgeProv}
          onChangeKnowledgeEnabled={(next): void => { void savePatch(agent.id, { knowledge_enabled: next }); }}
          onResetKnowledgeEnabled={(): void => { void resetFields(agent.id, row, ['knowledge_enabled']); }}
        />

        <AssetOutputPathOverride
          id={`override-output-path-${agent.id}`} agent={agent} boundLayer="project" projectId={projectId}
          onChange={(next): void => { void (next !== null ? savePatch(agent.id, { asset_output_path: next }) : resetFields(agent.id, row, ['asset_output_path'])); }}
        />
      </article>
    );
  }

  const allAgentsProvider: HarnessId = allAgentsPatch.provider ?? harnesses[0]?.descriptor.harness_id ?? 'ClaudeCode';
  const allAgentsAttached = (allAgentsPatch.items_added ?? []).map((id) => ({
    item: libraryMap.get(id) ?? fallbackLibItem(id),
    layer: 'project_all_agents' as OverrideLayer,
  }));

  return (
    <section data-testid="project-agents-overrides-view" aria-label={projectName !== undefined ? t('projectOverrides.ariaNamed', { name: projectName }) : t('projectOverrides.title')} className={cn('w-full text-foreground', className)}>
      <PageContainer width="wide" className="gap-5">
        <PageHeader level={2} title={t('projectOverrides.title')} description={t('projectOverrides.lead')} />

        {conflictMessage !== null ? (
          <div role="alert" data-testid="project-overrides-conflict-banner" className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-status-warning/50 bg-status-warning/10 px-3.5 py-2.5 text-foreground">
            <div className="min-w-0 flex-1">
              <p className="text-xs font-semibold text-status-warning">{t('projectOverrides.conflict')}</p>
              <p className="mt-0.5 text-xs text-foreground/90">{conflictMessage}</p>
            </div>
            <Button variant="secondary" size="sm" testId="project-overrides-reload-button" onClick={(): void => { void useOverridesStore.getState().loadProjectOverrides(resolvedClient, projectId); }}>
              <Icon name="refresh-cw" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" /><span>{t('projectOverrides.reload')}</span>
            </Button>
          </div>
        ) : null}

        {error !== null ? (
          <ErrorBanner testId="project-overrides-error-banner" title={t('projectOverrides.error')} messages={[error]} onDismiss={(): void => { useOverridesStore.getState().clearError(); }} />
        ) : null}

        <div className={cn('grid gap-5', showLibraryPanel && enabledLibraryItems.length > 0 ? 'xl:grid-cols-[minmax(0,1fr)_18rem] xl:items-start' : '')}>
          <div className="flex min-w-0 flex-col gap-5">
            <article
              {...part('card', { state: dropTargetKey === 'all-agents' ? 'attention' : undefined })}
              data-testid="project-overrides-all-agents-row" {...makeDropProps('all-agents', handleAttachAll)}
              className={cn('flex flex-col gap-3 rounded-lg border bg-card p-4 text-card-foreground shadow-card transition-colors', dropTargetKey === 'all-agents' ? 'border-primary ring-2 ring-primary/25' : 'border-border')}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h3 className="text-sm font-semibold text-foreground">{t('modelControl.layer.project_all_agents')}</h3>
                  <p className="text-xs text-muted-foreground">{t('projectOverrides.allLead')}</p>
                </div>
                {hasActivePatch(allAgentsPatch) ? (
                  <Button variant="ghost" size="xs" testId="project-overrides-all-agents-reset" onClick={(): void => { void resetRow(null); }}>
                    <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{t('projectOverrides.resetAll')}</span>
                  </Button>
                ) : null}
              </div>
              <ModelControl
                boundLayer="project_all_agents" allowProviderChange={true} provider={allAgentsProvider}
                model={allAgentsPatch.model ?? null} effort={allAgentsPatch.effort ?? null}
                modelProvenance={{ layer: allAgentsPatch.model != null ? 'project_all_agents' : 'agent', supported: true }}
                effortProvenance={{ layer: allAgentsPatch.effort != null ? 'project_all_agents' : 'agent', supported: true }}
                harnesses={harnesses} agentLabel={t('modelControl.layer.project_all_agents')} providerTestId="all-agents-provider"
                modelTestId="all-agents-model" effortTestId="all-agents-effort" resetTestId="all-agents-model-reset"
                onChange={(next): void => { void savePatch(null, { provider: next.provider, model: next.model, effort: next.effort }); }}
                onReset={(): void => { void resetFields(null, allAgentsRow, ['provider', 'model', 'effort']); }}
              />
              <SharedFieldControls
                targetKey="all-agents" boundLayer="project_all_agents" contextMode={allAgentsPatch.context_mode ?? 'fresh'}
                contextProvenance={{ layer: allAgentsPatch.context_mode != null ? 'project_all_agents' : 'agent', supported: true }}
                envNames={allAgentsPatch.env_names ?? []}
                envProvenance={{ layer: (allAgentsPatch.env_names?.length ?? 0) > 0 ? 'project_all_agents' : 'agent', supported: true }}
                attachedItems={allAgentsAttached} removedItems={[]} pickedItem={pickedItem}
                onChangeContextMode={(next): void => { void savePatch(null, { context_mode: next }); }}
                onResetContextMode={(): void => { void resetFields(null, allAgentsRow, ['context_mode']); }}
                onChangeEnvNames={(next): void => { void savePatch(null, { env_names: [...next] }); }}
                onResetEnvNames={(): void => { void resetFields(null, allAgentsRow, ['env_names']); }}
                onAttachLibraryItem={handleAttachAll}
                onDetachLibraryItem={(id): void => { void savePatch(null, { items_added: (allAgentsPatch.items_added ?? []).filter((x) => x !== id) }); }}
                showBrainWriteGrant={activeGrants.brainWrite} showKnowledgeGrant={activeGrants.knowledgeEnabled}
                brainWrite={allAgentsPatch.brain_write ?? false}
                brainWriteProvenance={{ layer: allAgentsPatch.brain_write != null ? 'project_all_agents' : 'agent', supported: true }}
                onChangeBrainWrite={(next): void => { void savePatch(null, { brain_write: next }); }}
                onResetBrainWrite={(): void => { void resetFields(null, allAgentsRow, ['brain_write']); }}
                knowledgeEnabled={allAgentsPatch.knowledge_enabled ?? true}
                knowledgeProvenance={{ layer: allAgentsPatch.knowledge_enabled != null ? 'project_all_agents' : 'agent', supported: true }}
                onChangeKnowledgeEnabled={(next): void => { void savePatch(null, { knowledge_enabled: next }); }}
                onResetKnowledgeEnabled={(): void => { void resetFields(null, allAgentsRow, ['knowledge_enabled']); }}
              />
            </article>

            <div data-testid="project-overrides-relevant-section" className="flex flex-col gap-3">
              <div className="flex items-center gap-2">
                <h2 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t('projectOverrides.relevant')}</h2>
                <Badge tone="neutral" className="tabular-nums">{String(relevantAgents.length)}</Badge>
              </div>
              {relevantAgents.length === 0 ? (
                <p {...part('well')} className="rounded-lg border border-dashed border-border bg-muted/30 px-3.5 py-3 text-xs text-muted-foreground">
                  {t('projectOverrides.relevantEmpty')}
                </p>
              ) : (
                <div className="flex flex-col gap-3">{relevantAgents.map(renderAgentRow)}</div>
              )}
            </div>

            <div data-testid="project-overrides-other-agents-section" className="flex flex-col gap-3">
              <button
                {...part('button', { variant: 'ghost', size: 'sm' })}
                type="button" aria-expanded={showOtherAgents} data-testid="project-overrides-other-agents-toggle"
                onClick={(): void => { setShowOtherAgents((prev) => !prev); }}
                className="flex w-fit cursor-pointer items-center gap-1.5 rounded-md px-1 py-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground transition-colors hover:text-foreground"
              >
                {showOtherAgents ? <Icon name="chevron-down" className="h-3.5 w-3.5" aria-hidden="true" /> : <Icon name="chevron-right" className="h-3.5 w-3.5" aria-hidden="true" />}
                <span>{t('modelControl.layer.project_all_agents')}</span>
                <Badge tone="neutral" className="tabular-nums">{String(otherAgents.length)}</Badge>
              </button>
              {showOtherAgents ? (
                <div data-testid="project-overrides-other-agents-list" className="flex flex-col gap-3">
                  {otherAgents.length === 0 ? <p className="text-xs text-muted-foreground">{t('projectOverrides.othersEmpty')}</p> : otherAgents.map(renderAgentRow)}
                </div>
              ) : null}
            </div>
          </div>

          {showLibraryPanel && enabledLibraryItems.length > 0 ? (
            <CompactLibraryPanel
              items={enabledLibraryItems} pickedItemId={pickedItemId} agentCount={0}
              onPickItem={setPickedItemId} onAttachAllAgents={handleAttachAll}
              onOpenLibrary={onOpenLibrary ?? ((): void => {})} className="xl:sticky xl:top-4"
            />
          ) : null}
        </div>
      </PageContainer>
    </section>
  );
}
