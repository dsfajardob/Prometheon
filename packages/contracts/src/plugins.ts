import type { ComponentType, ReactNode } from 'react';
import type {
  AgentProfile,
  AssetHandle,
  BreakReason,
  BrowseDirectoryResponse,
  EntityVersionSummary,
  FlowEdge,
  FlowGraph,
  FlowId,
  FlowNode,
  FlowSummary,
  FlowValue,
  GuardWarningEvent,
  HarnessCommandReport,
  HarnessCommandSpec,
  HarnessDescriptor,
  HarnessDetection,
  InvocationPromptPartsResponse,
  InvocationRecord,
  LinkedFolder,
  LogStream,
  NodeId,
  NodeKind,
  NodePosition,
  NodeRunStatus,
  OutputCheckResult,
  OutputKind,
  PluginAgentSwitchDef,
  PluginId,
  PluginListEntry,
  PluginOverride,
  PortDataType,
  PortSpec,
  ProjectId,
  QuotaStatus,
  Session,
  TokenUsage,
  ToolCallRecord,
  TurnId,
} from './bindings';
import { SESSION_VIEW_TABS } from './projectsAgents';
import type { SessionViewTab } from './projectsAgents';

export type NodeKindTag =
  | 'Start'
  | 'End'
  | 'Input'
  | 'Agent'
  | 'Code'
  | 'LoopController'
  | 'Router'
  | 'SubFlow';

export interface PortSchema extends PortSpec {
  readonly description?: string;
}

export interface NodeRuntimeState {
  readonly nodeId: NodeId;
  readonly status: NodeRunStatus;
  readonly iteration: number;
  readonly tokenUsage: TokenUsage;
  readonly quotaStatus: QuotaStatus;
  readonly breakReason: BreakReason | null;
  readonly outputs: Readonly<Record<string, FlowValue>>;
  readonly logAsset: AssetHandle | null;
  readonly error: string | null;
  /** The node's latest invocation, once the run's events carry it. */
  readonly invocationId?: string | null | undefined;
  /** The loop or stall guard counting toward its limit on the running node, before it trips. */
  readonly guardWarning?: GuardWarningEvent | null | undefined;
  /** When its last Running state came (Unix ms, the event's time): the start of the round that runs now. */
  readonly startedAtMs?: number | null | undefined;
  /** How long its last ended round took, from its Running state to the state that ended it. */
  readonly lastMs?: number | null | undefined;
}

/**
 * What a Code node's card knows of its time besides its run: the round cap of the loop it sits in.
 * The flow editor has no project's history, so the card says no usual time (the session views do,
 * from `GET /api/sessions/{id}/code-nodes`).
 */
export interface CodeNodeTiming {
  readonly maxRounds: number | null;
}

/**
 * A file the picker lists in a folder (`GET /api/fs/browse?include_files=true`), the shape of the
 * daemon's `FsFileEntry`. Once that wire type is generated, this and `BrowseWithFilesResponse` can
 * become aliases of it and of `BrowseDirectoryResponse`.
 */
export interface BrowseFileEntry {
  readonly name: string;
  readonly path: string;
  readonly is_hidden: boolean;
}

/** A folder's answer with its files, when they were asked for; an older daemon sends none. */
export type BrowseWithFilesResponse = BrowseDirectoryResponse & {
  readonly files?: readonly BrowseFileEntry[] | null | undefined;
};

export interface LogLineEntry {
  readonly stream: LogStream;
  readonly text: string;
  readonly timestampUnixMs: number;
}

export interface NodeCardProps {
  readonly node: FlowNode;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly footerSlot?: ReactNode | undefined;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  /** A Code node's loop and usual time, for its time line. */
  readonly codeTiming?: CodeNodeTiming | undefined;
}

export interface NodeConfigEditorProps {
  readonly node: FlowNode;
  readonly onChange: (updated: FlowNode) => void;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  /** True when the node is a review adviser in its flow and may carry the `stops_yolo` switch. */
  readonly isReviewAdviser?: boolean | undefined;
  /** Updates `stops_yolo` for an adviser node (e.g. undoable store mutation). */
  readonly onStopsYoloChange?: ((stopsYolo: boolean) => void) | undefined;
  /** A loop's editor: the fields of the Code node whose result comes back to it, for the chips of its stop condition. */
  readonly loopFields?: readonly string[] | undefined;
  /** A loop's editor: the fields the save check holds its stop condition to (its only member is a Code node declaring them). */
  readonly loopCheckedFields?: readonly string[] | null | undefined;
}

export interface NodePlugin {
  readonly kind: NodeKindTag;
  readonly displayName: string;
  readonly description: string;
  readonly accentClass: string;
  readonly createDefaultNode: (id: NodeId, position: NodePosition) => FlowNode;
  readonly getPorts: (node: FlowNode) => {
    readonly inputs: readonly PortSchema[];
    readonly outputs: readonly PortSchema[];
  };
  readonly CardComponent: ComponentType<NodeCardProps>;
  readonly ConfigEditorComponent?: ComponentType<NodeConfigEditorProps>;
}

export interface InspectorPanelProps {
  readonly node: FlowNode;
  readonly runtime: NodeRuntimeState | undefined;
  readonly logs: readonly LogLineEntry[];
  readonly apiBaseUrl: string;
  readonly onClose: () => void;
  readonly onUpdateNode?: (updated: FlowNode) => void;
  readonly graph?: FlowGraph | undefined;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  readonly registry?: PluginRegistry | undefined;
  readonly onReplaceNode?:
    | ((replacement: FlowNode, remappedEdges: readonly FlowEdge[]) => void)
    | undefined;
  /** Reads an invocation's logged tool calls; injected by the canvas, null fetches nothing. */
  readonly loadToolCalls?: ((invocationId: string) => Promise<readonly ToolCallRecord[]>) | null | undefined;
  /** The node's latest invocation, when the run's events named it. */
  readonly invocationId?: string | null | undefined;
  /** Reads an invocation's stored record (stuck details, fallback move); null fetches nothing. */
  readonly loadInvocation?: ((invocationId: string) => Promise<InvocationRecord>) | null | undefined;
  /** Declared agent switches of currently enabled plugins. */
  readonly pluginSwitches?: readonly PluginSwitchOption[] | undefined;
  /** The flows a flow step may run, for its picker; injected by the canvas. */
  readonly availableFlows?: readonly FlowSummary[] | undefined;
  /** Reads a flow's saved versions, newest first; null fetches nothing. */
  readonly loadFlowVersions?:
    | ((flowId: FlowId) => Promise<readonly EntityVersionSummary[]>)
    | null
    | undefined;
  /** The project's linked folders, for a flow step's folder narrowing. */
  readonly projectFolders?: readonly LinkedFolder[] | undefined;
  /** Reads an invocation's prompt parts with their tokens by source; null fetches nothing. */
  readonly loadPromptParts?: ((invocationId: string) => Promise<InvocationPromptPartsResponse>) | null | undefined;
  /**
   * The panel covers the canvas (below 1280px). The host then holds the focus and keeps Tab inside
   * itself, its mode tabs included, so the panel's own drawer stays docked and never traps.
   */
  readonly overlay?: boolean | undefined;
  /** The open project's folder: a Code node's file is a path inside it; absent with no project open. */
  readonly projectRoot?: string | undefined;
  /** Lists a folder with its files, for picking a Code node's file; null lists nothing. */
  readonly browseFiles?: ((path?: string, includeHidden?: boolean) => Promise<BrowseWithFilesResponse>) | null | undefined;
  /** The round cap of the loop the node sits in; null or absent outside a loop. */
  readonly loopMaxRounds?: number | null | undefined;
}

export interface InspectorPlugin {
  readonly id: string;
  readonly label: string;
  readonly supports: (node: FlowNode) => boolean;
  readonly loadComponent: () => Promise<{
    readonly default: ComponentType<InspectorPanelProps>;
  }>;
}

// ── Harness screens ─────────────────────────────────────────────────────────────────────
// Each CLI harness has its own screen behind one shared interface, with its own displays for
// its own commands (`/usage` reads differently in one CLI than `/status` does in another).

export interface HarnessScreenProps {
  readonly descriptor: HarnessDescriptor;
  readonly detection: HarnessDetection;
  /** Runs one of the harness's personalized commands for real and returns what it reported. */
  readonly runCommand: (command: string) => Promise<HarnessCommandReport>;
}

export interface HarnessCommandDisplayProps {
  readonly descriptor: HarnessDescriptor;
  readonly spec: HarnessCommandSpec;
  readonly report: HarnessCommandReport;
}

/**
 * The lazily loaded part of a harness screen. The shared shell owns the list of commands,
 * runs them and keeps their reports; a screen adds what is particular to its CLI and supplies
 * the displays for its own commands.
 */
export interface HarnessScreenModule {
  readonly Screen: ComponentType<HarnessScreenProps>;
  /**
   * This harness's own displays, keyed by command name as its definition file spells it
   * (`/usage`). A command without an entry is shown by the default display.
   */
  readonly commandDisplays: Readonly<
    Record<string, ComponentType<HarnessCommandDisplayProps>>
  >;
}

export interface HarnessScreenPlugin {
  /** The `harness_class` of the harness descriptor this screen is for. */
  readonly harnessClass: string;
  /**
   * Loads the screen and its command displays together, which is why it is not a plain
   * `loadComponent`. Each call starts a new load: the caller keeps the promise per plugin
   * and never calls this during render.
   */
  readonly load: () => Promise<HarnessScreenModule>;
}

// ── Session views ───────────────────────────────────────────────────────────────────────
// A session has exactly the nine views of `SESSION_VIEW_TABS`, in that order. A feature that
// needs more room adds a section inside one of them; it never adds a view.

export type SessionViewId = SessionViewTab;

/** What a view is decided on and drawn from. */
export interface SessionViewContext {
  readonly session: Session;
  readonly agents: readonly AgentProfile[];
  readonly flows: readonly FlowGraph[];
}

/**
 * What every session view receives. Views read live data and write (cards, turns, answers)
 * through the session store of the domain package; nothing that fetches is passed in here.
 */
export interface SessionViewProps extends SessionViewContext {
  /** The turn the views share as their selection. */
  readonly selectedTurnId: TurnId | null;
  readonly onSelectTurn: (turnId: TurnId) => void;
  /** Jumps to another view of the same session. A view that is not visible is ignored. */
  readonly onOpenView: (viewId: SessionViewId) => void;
  /** The views this session shows, in order, so a view can hide a link to one that is not. */
  readonly visibleViewIds: readonly SessionViewId[];
  /** Opens the one dialog that adds a turn to the session. */
  readonly onAddTurn: () => void;
}

export interface SessionViewPlugin {
  readonly id: SessionViewId;
  readonly label: string;
  /** Whether the view applies (the board needs an output of kind cards somewhere). */
  readonly isAvailable: (context: SessionViewContext) => boolean;
  readonly loadComponent: () => Promise<{
    readonly default: ComponentType<SessionViewProps>;
  }>;
}

// ── Output renderers ────────────────────────────────────────────────────────────────────
// How an output of each kind is shown for review and inspection.

export interface OutputRendererProps {
  readonly kind: OutputKind;
  /** The output's name as its step declares it. */
  readonly name: string;
  /** `null` when nothing was submitted. */
  readonly value: FlowValue | null;
  /** `null` when the output has not been checked. */
  readonly check: OutputCheckResult | null;
  readonly apiBaseUrl: string;
}

export interface OutputRendererPlugin {
  readonly kind: OutputKind;
  readonly loadComponent: () => Promise<{
    readonly default: ComponentType<OutputRendererProps>;
  }>;
}

// ── Settings sections ───────────────────────────────────────────────────────────────────
// The Settings screen is one quiet list of sections; a section enters only through this
// interface (D-063). Sections read and write through the settings store of the domain
// package; nothing that fetches is passed in here.

/** What decides whether a section is listed. */
export interface SettingsSectionContext {
  /** False when the app runs without a daemon (tests, offline bundle). */
  readonly hasDaemon: boolean;
  readonly activeProjectId: ProjectId | null;
}

export interface SettingsSectionProps {
  /** A section whose rows keep their own Save reports unsaved edits here. */
  readonly onDirtyChange: (dirty: boolean) => void;
  /** The search entry the user picked, so the section can scroll to and focus its row. */
  readonly focusedEntryId: string | null;
}

/** One row the Settings search finds without loading the section. */
export interface SettingsSearchEntry {
  readonly id: string;
  readonly label: string;
  readonly keywords: readonly string[];
}

export interface SettingsSectionPlugin {
  readonly id: string;
  readonly label: string;
  /** Position in the list, lowest first (Personal 10 … About 90). */
  readonly order: number;
  readonly loadComponent: () => Promise<{
    readonly default: ComponentType<SettingsSectionProps>;
  }>;
  /** Listed always when left out. */
  readonly isAvailable?: ((context: SettingsSectionContext) => boolean) | undefined;
  readonly searchEntries?: (() => readonly SettingsSearchEntry[]) | undefined;
}

/** The extension points beyond nodes and inspectors. Every list may be left out. */
export interface PluginRegistryExtensions {
  readonly harnessScreens?: readonly HarnessScreenPlugin[] | undefined;
  /** Used for a harness that has no screen of its own. */
  readonly defaultHarnessScreen?: HarnessScreenPlugin | undefined;
  /** At most one plugin per view; a second one for the same view is an error. */
  readonly sessionViews?: readonly SessionViewPlugin[] | undefined;
  readonly outputRenderers?: readonly OutputRendererPlugin[] | undefined;
  /** Used for an output kind that has no renderer of its own. */
  readonly defaultOutputRenderer?: OutputRendererPlugin | undefined;
  /** At most one plugin per section id; a second one is an error. */
  readonly settingsSections?: readonly SettingsSectionPlugin[] | undefined;
}

export interface PluginRegistry {
  readonly nodes: Readonly<Record<NodeKindTag, NodePlugin>>;
  readonly inspectors: readonly InspectorPlugin[];
  readonly getNodePlugin: (kind: NodeKind) => NodePlugin;
  readonly getInspectorsForNode: (node: FlowNode) => readonly InspectorPlugin[];
  /**
   * The screen of a harness class, or the default screen. `undefined` only when neither was
   * registered.
   */
  readonly getHarnessScreen: (harnessClass: string) => HarnessScreenPlugin | undefined;
  /** The registered session views in the fixed order of `SESSION_VIEW_TABS`. */
  readonly listSessionViews: () => readonly SessionViewPlugin[];
  /**
   * The renderer of an output kind, or the default renderer. `undefined` only when neither
   * was registered.
   */
  readonly getOutputRenderer: (kind: OutputKind) => OutputRendererPlugin | undefined;
  /** The registered settings sections by `order`, then by `id`. */
  readonly listSettingsSections: () => readonly SettingsSectionPlugin[];
}

export const CANONICAL_PORTS = {
  START_OUT: 'out',
  END_IN: 'in',
  INPUT_OUT: 'out',
  HARNESS_IN_WORKSPACE: 'workspace',
  HARNESS_IN_PROMPT: 'prompt',
  HARNESS_IN_ASSET: 'asset',
  HARNESS_IN_FEEDBACK: 'feedback',
  HARNESS_OUT_WORKSPACE: 'workspace',
  HARNESS_OUT_RESULT: 'result',
  HARNESS_OUT_TEXT: 'text',
  HARNESS_OUT_ASSET: 'asset',
  LOOP_IN: 'in',
  LOOP_FEEDBACK: 'feedback',
  LOOP_CONTINUE: 'continue',
  LOOP_EXIT: 'exit',
  LOOP_BREAK_REASON: 'break_reason',
  ROUTER_IN: 'in',
  ROUTER_OUT: 'out',
} as const;

export function getNodeKindTag(kind: NodeKind): NodeKindTag {
  if ('Start' in kind) {
    return 'Start';
  }
  if ('End' in kind) {
    return 'End';
  }
  if ('Input' in kind) {
    return 'Input';
  }
  if ('Agent' in kind || 'Harness' in kind) {
    return 'Agent';
  }
  if ('Code' in kind) {
    return 'Code';
  }
  if ('LoopController' in kind) {
    return 'LoopController';
  }
  if ('Router' in kind) {
    return 'Router';
  }
  if ('SubFlow' in kind) {
    return 'SubFlow';
  }
  return kind satisfies never;
}

export { getFlowNodeAgentId } from './flowNodeUtils';

export function getFlowValueDataType(value: FlowValue): PortDataType | null {
  if (value === 'Skip') {
    return null;
  }
  if ('Text' in value) {
    return 'Text';
  }
  if ('Json' in value) {
    return 'Json';
  }
  if ('Asset' in value) {
    return 'Asset';
  }
  if ('Workspace' in value) {
    return 'Workspace';
  }
  return value satisfies never;
}

export function isPortCompatible(
  source: PortDataType,
  target: PortDataType,
): boolean {
  if (target === 'Any') {
    return true;
  }
  return source === target;
}

export function createDefaultPortsForKind(kind: NodeKind): {
  readonly inputs: PortSpec[];
  readonly outputs: PortSpec[];
} {
  if ('Start' in kind) {
    return {
      inputs: [],
      outputs: [
        {
          id: CANONICAL_PORTS.START_OUT,
          label: 'Start',
          data_type: 'Text',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  if ('End' in kind) {
    return {
      inputs: [],
      outputs: [],
    };
  }
  if ('Input' in kind) {
    const dataType = getFlowValueDataType(kind.Input.value) ?? 'Any';
    return {
      inputs: [],
      outputs: [
        {
          id: CANONICAL_PORTS.INPUT_OUT,
          label: 'Output',
          data_type: dataType,
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  if ('Agent' in kind || 'Code' in kind || 'Harness' in kind || 'SubFlow' in kind) {
    return {
      inputs: [
        {
          id: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
          label: 'Workspace',
          data_type: 'Workspace',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          label: 'Prompt',
          data_type: 'Text',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_IN_ASSET,
          label: 'Asset',
          data_type: 'Asset',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          label: 'Feedback',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
      ],
      outputs: [
        {
          id: CANONICAL_PORTS.HARNESS_OUT_WORKSPACE,
          label: 'Workspace',
          data_type: 'Workspace',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          label: 'Result JSON',
          data_type: 'Json',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          label: 'Stdout Text',
          data_type: 'Text',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_OUT_ASSET,
          label: 'Output Asset',
          data_type: 'Asset',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  if ('LoopController' in kind) {
    return {
      inputs: [
        {
          id: CANONICAL_PORTS.LOOP_IN,
          label: 'Entry',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.LOOP_FEEDBACK,
          label: 'Loop Feedback',
          data_type: 'Any',
          required: false,
          is_loop_feedback: true,
        },
      ],
      outputs: [
        {
          id: CANONICAL_PORTS.LOOP_CONTINUE,
          label: 'Continue',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.LOOP_EXIT,
          label: 'Exit',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.LOOP_BREAK_REASON,
          label: 'Break Reason',
          data_type: 'Json',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  if ('Router' in kind) {
    const routes = kind.Router.routes ?? [];
    const outputs: PortSpec[] =
      routes.length === 0
        ? [
            {
              id: CANONICAL_PORTS.ROUTER_OUT,
              label: 'Out',
              data_type: 'Any',
              required: false,
              is_loop_feedback: false,
            },
          ]
        : routes.map((rule) => ({
            id: rule.target_port ?? rule.id,
            label: rule.label ?? (rule.is_default ? 'Default' : rule.id),
            data_type: 'Any',
            required: false,
            is_loop_feedback: false,
          }));
    return {
      inputs: [
        {
          id: CANONICAL_PORTS.ROUTER_IN,
          label: 'In',
          data_type: 'Any',
          required: true,
          is_loop_feedback: false,
        },
      ],
      outputs,
    };
  }
  return kind satisfies never;
}

/** One declared agent switch of an enabled plugin, ready for an editor or override panel to draw. */
export interface PluginSwitchOption {
  readonly pluginId: PluginId;
  readonly pluginName: string;
  readonly switchDef: PluginAgentSwitchDef;
}

/**
 * Collects every declared `agent_switches` entry from plugins whose `state === 'on'`,
 * in plugin order then declaration order. Off, unapproved, or incompatible plugins contribute none.
 */
export function activePluginSwitches(
  installed: readonly PluginListEntry[],
): readonly PluginSwitchOption[] {
  return installed.flatMap((entry) =>
    entry.state === 'on'
      ? (entry.manifest.contributes?.agent_switches ?? []).map((switchDef) => ({
          pluginId: entry.manifest.plugin_id,
          pluginName: entry.manifest.name,
          switchDef,
        }))
      : [],
  );
}

/** Valid legacy top-level switch key shape (`[a-z0-9_]{1,64}`). */
export const LEGACY_SWITCH_KEY_RE: RegExp = /^[a-z0-9_]{1,64}$/;

/** Known keys of `AgentConfigFile` (excluded when collecting legacy top-level boolean switches). */
export const KNOWN_AGENT_CONFIG_KEYS: ReadonlySet<string> = new Set([
  'schema_version', 'agent_id', 'name', 'role', 'category', 'backing_kind', 'harness_class',
  'provider', 'model', 'effort', 'system_prompt', 'main_prompt', 'output_contract', 'tools',
  'fallback_models', 'fallback_when_judging', 'fallbacks', 'capabilities', 'budgets',
  'icon_glyph', 'icon_color', 'context_mode', 'env_names', 'sort_index', 'runtime_kind',
  'source_path', 'approved_hash', 'recognized_framework', 'custom_program_enabled',
  'library_item_id', 'entry_rel_path', 'declared_env_names', 'declared_timeout_secs',
  'model_hint', 'declaration_hash', 'declared_inputs', 'declared_outputs', 'loop_guard',
  'definition_version', 'asset_worker', 'plugins', 'coordinator_commands',
]);

/** Known keys of `AgentOverride` (excluded when collecting legacy top-level boolean switches). */
export const KNOWN_AGENT_OVERRIDE_KEYS: ReadonlySet<string> = new Set([
  'provider', 'model', 'temperature', 'sub_agents', 'items_added', 'items_removed', 'fallbacks',
  'fallback_when_judging', 'plugins', 'effort', 'system_prompt', 'main_prompt', 'tools',
  'budgets', 'fallback_models', 'context_mode', 'env_names', 'enabled', 'asset_output_path',
]);

/**
 * True when `(pluginId, switchId)` may write or its declaring plugin/switch is not installed
 * (fail closed). Known switches declared with `writes: false` return `false`.
 */
export function isPluginSwitchWritable(
  installed: readonly PluginListEntry[] | undefined,
  pluginId: PluginId,
  switchId: string,
): boolean {
  if (installed === undefined) return true;
  const plugin = installed.find((entry) => entry.manifest.plugin_id === pluginId);
  const def = plugin?.manifest.contributes?.agent_switches?.find((s) => s.id === switchId);
  return def !== undefined ? def.writes === true : true;
}

/**
 * True when a legacy top-level boolean key `key` may write or no installed plugin declares a
 * read-only switch with that id (fail closed).
 */
export function isLegacySwitchWritable(
  installed: readonly PluginListEntry[] | undefined,
  key: string,
): boolean {
  if (installed === undefined) return true;
  let foundAny = false;
  for (const entry of installed) {
    for (const def of entry.manifest.contributes?.agent_switches ?? []) {
      if (def.id === key) {
        foundAny = true;
        if (def.writes === true) return true;
      }
    }
  }
  return !foundAny;
}

/** Collects unknown top-level `[a-z0-9_]{1,64}` boolean keys from a parsed object. */
export function extractLegacySwitchBooleans(
  obj: object,
  knownKeys: ReadonlySet<string>,
): Record<string, boolean> {
  const out: Record<string, boolean> = {};
  for (const key of Object.keys(obj)) {
    if (knownKeys.has(key) || !LEGACY_SWITCH_KEY_RE.test(key)) continue;
    const val: unknown = Reflect.get(obj, key);
    if (typeof val === 'boolean') {
      out[key] = val;
    }
  }
  return out;
}

/**
 * Migrates any legacy top-level boolean keys matching an installed plugin's declared
 * `agent_switches` into `plugins[pluginId].switches[id]` without overwriting explicit values.
 */
export function migrateLegacySwitchBooleans(
  legacy: Readonly<Record<string, boolean>>,
  plugins: Readonly<Record<string, PluginOverride>> | null | undefined,
  installed: readonly PluginListEntry[],
): Record<string, PluginOverride> | undefined {
  let next: Record<string, PluginOverride> | undefined = plugins != null ? { ...plugins } : undefined;
  for (const entry of installed) {
    for (const def of entry.manifest.contributes?.agent_switches ?? []) {
      const val = legacy[def.id];
      if (typeof val === 'boolean' && getPluginSwitchValue(next, entry.manifest.plugin_id, def.id) === undefined) {
        next = setPluginSwitch(next, entry.manifest.plugin_id, def.id, val);
      }
    }
  }
  return next;
}

/** Reads one switch's explicit value from a `plugins` override map; `undefined` when inherited. */
export function getPluginSwitchValue(
  plugins: Readonly<Record<string, PluginOverride>> | null | undefined,
  pluginId: PluginId,
  switchId: string,
): boolean | undefined {
  const val = plugins?.[pluginId]?.switches?.[switchId];
  return typeof val === 'boolean' ? val : undefined;
}

/** Returns a new `plugins` override map with `pluginId.switches[switchId]` set to `value`. */
export function setPluginSwitch(
  plugins: Readonly<Record<string, PluginOverride>> | null | undefined,
  pluginId: PluginId,
  switchId: string,
  value: boolean,
): Record<string, PluginOverride> {
  const existing = plugins?.[pluginId];
  return {
    ...(plugins ?? {}),
    [pluginId]: {
      ...(existing ?? {}),
      switches: {
        ...(existing?.switches ?? {}),
        [switchId]: value,
      },
    },
  };
}

/**
 * Returns a new `plugins` override map with `pluginId.switches[switchId]` removed, pruning empty
 * `switches`, empty plugin entries, and returning `undefined` when nothing remains.
 */
export function clearPluginSwitch(
  plugins: Readonly<Record<string, PluginOverride>> | null | undefined,
  pluginId: PluginId,
  switchId: string,
): Record<string, PluginOverride> | undefined {
  const existing = plugins?.[pluginId];
  if (existing?.switches == null || !(switchId in existing.switches)) {
    return plugins != null ? { ...plugins } : undefined;
  }
  const restSwitches: Record<string, boolean> = {};
  for (const [k, v] of Object.entries(existing.switches)) {
    if (k !== switchId) restSwitches[k] = v;
  }
  const nextEntry: PluginOverride = { ...existing };
  if (Object.keys(restSwitches).length > 0) {
    nextEntry.switches = restSwitches;
  } else {
    delete nextEntry.switches;
  }
  const nextPlugins: Record<string, PluginOverride> = { ...(plugins ?? {}) };
  if (
    nextEntry.enabled !== undefined ||
    nextEntry.settings !== undefined ||
    nextEntry.context_providers !== undefined ||
    nextEntry.switches !== undefined
  ) {
    nextPlugins[pluginId] = nextEntry;
  } else {
    delete nextPlugins[pluginId];
  }
  return Object.keys(nextPlugins).length > 0 ? nextPlugins : undefined;
}

export function createPluginRegistry(
  nodePlugins: readonly NodePlugin[],
  inspectorPlugins: readonly InspectorPlugin[],
  extensions: PluginRegistryExtensions = {},
): PluginRegistry {
  let startPlugin: NodePlugin | undefined;
  let endPlugin: NodePlugin | undefined;
  let inputPlugin: NodePlugin | undefined;
  let agentPlugin: NodePlugin | undefined;
  let codePlugin: NodePlugin | undefined;
  let loopPlugin: NodePlugin | undefined;
  let routerPlugin: NodePlugin | undefined;
  let subflowPlugin: NodePlugin | undefined;

  for (const plugin of nodePlugins) {
    switch (plugin.kind) {
      case 'Start':
        startPlugin = plugin;
        break;
      case 'End':
        endPlugin = plugin;
        break;
      case 'Input':
        inputPlugin = plugin;
        break;
      case 'Agent':
        agentPlugin = plugin;
        break;
      case 'Code':
        codePlugin = plugin;
        break;
      case 'LoopController':
        loopPlugin = plugin;
        break;
      case 'Router':
        routerPlugin = plugin;
        break;
      case 'SubFlow':
        subflowPlugin = plugin;
        break;
      default: {
        const exhaustive: never = plugin.kind;
        throw new Error(`Unknown node plugin kind: ${String(exhaustive)}`);
      }
    }
  }

  if (
    !startPlugin ||
    !endPlugin ||
    !inputPlugin ||
    !agentPlugin ||
    !loopPlugin ||
    !routerPlugin
  ) {
    throw new Error(
      'PluginRegistry requires Start, End, Input, Agent, LoopController, and Router plugins.',
    );
  }

  const nodes: Readonly<Record<NodeKindTag, NodePlugin>> = Object.freeze({
    Start: startPlugin,
    End: endPlugin,
    Input: inputPlugin,
    Agent: agentPlugin,
    Code: codePlugin ?? agentPlugin,
    LoopController: loopPlugin,
    Router: routerPlugin,
    SubFlow: subflowPlugin ?? agentPlugin,
  });

  const inspectors = [...inspectorPlugins];
  const harnessScreens = [...(extensions.harnessScreens ?? [])];
  const outputRenderers = [...(extensions.outputRenderers ?? [])];
  const registeredViews = extensions.sessionViews ?? [];
  const sessionViews = SESSION_VIEW_TABS.flatMap((id) => {
    const matches = registeredViews.filter((view) => view.id === id);
    if (matches.length > 1) {
      throw new Error(`Session view "${id}" is registered more than once.`);
    }
    return matches;
  });

  const settingsSections = [...(extensions.settingsSections ?? [])].sort(
    (a, b) => a.order - b.order || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
  );
  settingsSections.forEach((section, index) => {
    if (settingsSections.findIndex((other) => other.id === section.id) !== index) {
      throw new Error(`Settings section "${section.id}" is registered more than once.`);
    }
  });

  return {
    nodes,
    get inspectors(): readonly InspectorPlugin[] {
      return [...inspectors];
    },
    getNodePlugin(kind: NodeKind): NodePlugin {
      return nodes[getNodeKindTag(kind)];
    },
    getInspectorsForNode(node: FlowNode): readonly InspectorPlugin[] {
      return inspectors.filter((inspector) => inspector.supports(node));
    },
    getHarnessScreen(harnessClass: string): HarnessScreenPlugin | undefined {
      return (
        harnessScreens.find((screen) => screen.harnessClass === harnessClass) ??
        extensions.defaultHarnessScreen
      );
    },
    listSessionViews(): readonly SessionViewPlugin[] {
      return [...sessionViews];
    },
    getOutputRenderer(kind: OutputKind): OutputRendererPlugin | undefined {
      return (
        outputRenderers.find((renderer) => renderer.kind === kind) ??
        extensions.defaultOutputRenderer
      );
    },
    listSettingsSections(): readonly SettingsSectionPlugin[] {
      return [...settingsSections];
    },
  };
}
