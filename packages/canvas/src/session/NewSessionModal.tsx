import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  ALL_TURN_OUTPUT_REQUIREMENTS,
  PlanWindowsContext,
  WINDOW_NOT_REPORTED,
  repeatProblems,
  tightestWindow,
  windowShare,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  AppetiteChoice,
  AssetKind,
  CardsBy,
  CommitAuthorMode,
  CreateSessionRequest,
  CreateSessionTurnInput,
  DeliveryPolicy,
  DisabledImpactSeverity,
  DisabledNodeEffect,
  FieldValidationError,
  FlowGraph,
  FlowId,
  FlowNode,
  FlowTemplateListEntry,
  FolderPreflightStatus,
  LinkedFolder,
  NodeId,
  OutputKind,
  OverrideLayer,
  PreRunEstimateResponse,
  Project,
  ProjectId,
  ProjectSpecSummary,
  Session,
  SessionAttachment,
  SessionFolderBinding,
  SessionNodeOverride,
  SessionPreflightResponse,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  SpecId,
  TurnOutputRequirement,
  YoloConfig,
} from '@prometheon/contracts';
import {
  blockersFromPreflight,
  computeSessionTemplateHasCardsContract,
  formatGitIdentity,
  gitIdentityBlockers,
  flowOutputsCode,
  isFlowNodeDisabled,
  isDisclaimerRequired,
  isYoloOn,
  parseAndValidateSessionTemplateJson,
  Spec002ApiError,
  useAgentRosterStore,
  useAppSettingsStore,
  useDisclaimerStore,
  usePluginsStore,
  useProjectStore,
  useSessionStore,
  withYoloSwitch,
} from '@prometheon/domain';
import type { EstimateApiClient, GitDeliveryApiClient, GitIdentityBlocker, Spec002ApiClient, Spec003ApiClient } from '@prometheon/domain';
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Button,
  FIELD_CLASS,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  SectionHeading,
  TermHint,
  ToggleGroup,
  ToggleGroupItem,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import { formatOverrideLayerLabel } from '@prometheon/nodes';
import {
  getOfflineBundledAgents,
  getOfflineBundledFlows,
  getOfflineBundledSessionTemplates,
} from '../offlineDefinitions';
import { RemovedModelWarnings } from '../settings/ModelsCatalogSettings';
import { pluginDisplayName, pluginIsListedOff, sessionTemplatePluginName } from '../flows/paletteHelpers';
import { DisableImpactConfirmModal } from '../flows/DisableImpactConfirmModal';
import { extractInputFields, formatLaunchSummary, isRepeatField, launchRepeat, setNodeEnabled } from './launchFormHelpers';
import { RepeatLaunchSection } from './RepeatLaunchSection';
import { SubFlowLaunchPreview } from './SubFlowLaunchPreview';
import { StudioLaunchReadiness, isStartAvailabilityCheck } from './StudioLaunchReadiness';
import { YoloSwitchesPopover } from './YoloSwitchesPopover';
import { EstimateRanges } from './EstimateRanges';
import { APPETITE_SIZES, appetiteLabel, appetiteMinutes, formatAppetiteMinutes } from './estimateFormat';
import { IdentityBlockerList, useProjectIdentity } from '../home/CommitIdentityChip';
import { ExecutionDisclaimerPanel } from '../trust/ExecutionDisclaimerPanel';
import { DeliveryTimingSelect, TargetBranchPicker, branchReadError, deliveryTimingLabel, folderHasGit } from '../workspace/TargetBranchPicker';
import { activePluginSwitches, clearPluginSwitch, getPluginSwitchValue, setPluginSwitch } from '@prometheon/contracts';
import type { PluginId } from '@prometheon/contracts';
import { AssetOutputPathOverride, withOutputPath } from '../workspace/ProjectAgentsOverridesView';
import { EnvironmentStartLine, sessionHarnessIds } from '../workspace/ProjectEnvironmentPanel';

function setSessionNodeSwitch(
  req: CreateSessionRequest,
  nodeId: NodeId,
  pluginId: PluginId,
  switchId: string,
  value: boolean | null,
): CreateSessionRequest {
  const others: SessionNodeOverride[] = [];
  let changes: SessionNodeOverride['changes'] = {};
  for (const ov of req.node_overrides ?? []) {
    if (ov.node_id === nodeId) changes = ov.changes;
    else others.push(ov);
  }
  const next = { ...changes };
  const nextPlugins = value === null
    ? clearPluginSwitch(next.plugins, pluginId, switchId)
    : setPluginSwitch(next.plugins, pluginId, switchId, value);
  if (nextPlugins === undefined) delete next.plugins;
  else next.plugins = nextPlugins;
  return {
    ...req,
    node_overrides: Object.keys(next).length > 0 ? [...others, { node_id: nodeId, changes: next }] : others,
  };
}

/**
 * Whether YOLO starts on, in the daemon's order: the project's, else the flow's default, else the
 * user's `default_yolo` (read when the form seeds, so the person sees the default before launch).
 */
function seedYoloEnabled(project: boolean | null | undefined, flowDefault: boolean): boolean {
  return project ?? (flowDefault || isYoloOn(useAppSettingsStore.getState().settings.default_yolo ?? {}));
}

/** What the start checks said: the daemon's answer, or why it refused these choices (a 422). */
type CheckOutcome =
  | { readonly answer: SessionPreflightResponse; readonly refusal: null }
  | { readonly answer: null; readonly refusal: string };

export interface NewSessionModalProps {
  readonly isOpen: boolean;
  readonly projects: readonly Project[];
  readonly defaultProjectId?: ProjectId | null | undefined;
  readonly specs?: readonly ProjectSpecSummary[] | undefined;
  readonly defaultSpecId?: SpecId | null | undefined;
  readonly defaultSpecVersion?: number | null | undefined;
  readonly agents: readonly AgentProfile[];
  /** Contributed flow templates carry `source_plugin_id` (shown as a quiet From <plugin> mark). */
  readonly flows?: readonly FlowTemplateListEntry[] | undefined;
  readonly spec002Client?: Spec002ApiClient | undefined;
  readonly spec003Client?: Spec003ApiClient | undefined;
  /** Reads who Git merges as per folder; without one nothing is read. */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  /** Reads the pre-run estimate of the chosen flow; without one nothing is read. */
  readonly estimateClient?: EstimateApiClient | undefined;
  readonly listFolderBranches?:
    | ((folderId: string) => Promise<readonly string[]>)
    | undefined;
  readonly onClose: () => void;
  readonly onCreated: (session: Session) => void;
}

function isWritableGitFolder(f: LinkedFolder): boolean {
  return f.access === 'ReadWrite' && f.is_git_repo !== false && f.link_status !== 'NonGit' && f.link_status !== 'NotFound' && f.link_status !== 'NotWritable';
}

function defaultCheckedFolderIds(project: Project | undefined): Set<string> {
  return new Set((project?.linked_folders ?? []).filter((f) => f.link_status !== 'NotFound').map((f) => f.id));
}

function defaultBranchMap(project: Project | undefined): Record<string, string> {
  // A detached checkout reports "HEAD", which is no branch to deliver into.
  return Object.fromEntries((project?.linked_folders ?? []).map((f) => [f.id, f.default_target_branch ?? (f.git_branch === 'HEAD' ? null : f.git_branch) ?? '']));
}

interface EditableTurnDraft {
  readonly key: string;
  readonly title: string;
  readonly round: number;
  readonly requires: string;
  readonly requirement: TurnOutputRequirement;
  readonly expectedKind: OutputKind;
  readonly outputDescription: string;
  readonly humanGate: boolean;
  readonly loopLabel: string;
  readonly agentNames: readonly string[];
}

const CUSTOM_PRESET_ID = 'custom';

const LABEL_CLASS = 'text-xs font-medium text-muted-foreground';

/** The launch choices a flow launch adds to the request; title, brief and turns are unused. */
const EMPTY_CHOICES: CreateSessionRequest = { title: '', brief: '', yolo_enabled: false, turns: [] };
/** How long the checks wait after the last letter of a typed value before running again. */
export const GIVEN_RECHECK_DELAY_MS = 300;

const IMPACT_BY_STATUS: Record<FolderPreflightStatus, DisabledImpactSeverity> = {
  Fail: 'breaks_flow',
  Warn: 'changes_flow',
  Pass: 'no_effect',
};

export function attachmentKind(mime: string): AssetKind {
  if (mime.startsWith('image/')) return 'Image';
  if (mime.startsWith('video/')) return 'Video';
  return mime.startsWith('text/') ? 'Text' : 'Binary';
}

/** The daemon's limits on the files of one launch. */
const MAX_ATTACHMENTS = 10;
const MAX_ATTACHMENT_BYTES = 10 * 1024 * 1024;

/** Why these files cannot be added to the `held` ones, or null when they can. */
function attachmentLimitError(held: number, files: readonly File[]): string | null {
  if (held + files.length > MAX_ATTACHMENTS) return translate(getLocale(), 'newSession.attachTooMany', { max: MAX_ATTACHMENTS });
  const big = files.find((f) => f.size > MAX_ATTACHMENT_BYTES);
  return big !== undefined ? translate(getLocale(), 'newSession.attachTooBig', { name: big.name }) : null;
}

/** Reads a file as a base64 data URL, the form the daemon stores attachments from. */
export function readAttachment(file: File): Promise<SessionAttachment> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = (): void => {
      resolve({ name: file.name, path: typeof reader.result === 'string' ? reader.result : '', kind: attachmentKind(file.type) });
    };
    reader.onerror = (): void => {
      reject(reader.error ?? new Error(`Could not read ${file.name}`));
    };
    reader.readAsDataURL(file);
  });
}

function buildCustomBlankTurnDraft(): EditableTurnDraft {
  return {
    key: 'custom-1',
    title: 'Turn 1',
    round: 1,
    requires: 'Session brief',
    requirement: 'Optional',
    expectedKind: 'Text',
    outputDescription: 'Optional turn output based on what is done',
    humanGate: false,
    loopLabel: '',
    agentNames: [],
  };
}

function enrichTemplateDocument(
  doc: SessionTemplateDocument,
  agents: readonly AgentProfile[],
  flows: readonly FlowGraph[],
): SessionTemplateDocument {
  const hasCards =
    doc.has_cards_contract ||
    computeSessionTemplateHasCardsContract(doc.config, agents, flows);
  return hasCards === doc.has_cards_contract
    ? doc
    : { ...doc, has_cards_contract: hasCards };
}

function mapTemplateConfigToTurnDrafts(
  config: SessionTemplateConfigFile,
  agents: readonly AgentProfile[],
  spec003Client: Spec003ApiClient | undefined,
): readonly EditableTurnDraft[] {
  const agentById = new Map<string, AgentProfile>();
  for (const agent of getOfflineBundledAgents(spec003Client)) {
    agentById.set(agent.id, agent);
  }
  for (const agent of agents) {
    agentById.set(agent.id, agent);
  }

  const sortedTurns = [...config.turns].sort(
    (a, b) => a.order_index - b.order_index,
  );

  return sortedTurns.map((turn, idx) => {
    const resolvedAgentNames: string[] = [];
    for (const agentId of turn.agent_ids ?? []) {
      const profile = agentById.get(agentId);
      const name = profile !== undefined ? profile.name : agentId;
      if (!resolvedAgentNames.includes(name)) {
        resolvedAgentNames.push(name);
      }
    }
    return {
      key: `${turn.id}-${String(idx)}`,
      title: turn.title,
      round: turn.round,
      requires: turn.requires,
      requirement: turn.output_spec.requirement,
      expectedKind: turn.output_spec.expected_kind ?? 'Text',
      outputDescription: turn.output_spec.description,
      humanGate: turn.human_gate,
      loopLabel: turn.loop_label ?? '',
      agentNames: resolvedAgentNames,
    };
  });
}

function NewSessionModalBody(
  props: Omit<NewSessionModalProps, 'isOpen'>,
): ReactElement {
  const {
    projects,
    defaultProjectId,
    specs: propSpecs,
    defaultSpecId,
    defaultSpecVersion,
    agents,
    flows,
    spec002Client,
    spec003Client,
    identityClient,
    estimateClient,
    listFolderBranches,
    onClose,
    onCreated,
  } = props;

  const resolvedFlows = useMemo<readonly FlowTemplateListEntry[]>(
    () => flows ?? getOfflineBundledFlows(spec003Client),
    [flows, spec003Client],
  );

  const [rawTemplates, setRawTemplates] = useState<
    readonly SessionTemplateDocument[]
  >(() => getOfflineBundledSessionTemplates(spec003Client));
  const [templatesLoadError, setTemplatesLoadError] = useState<string | null>(
    null,
  );
  // A session template of a plugin the list shows as not on is hidden, as in the gallery.
  const installedPlugins = usePluginsStore((state) => state.installed);
  const activeSwitches = useMemo(() => activePluginSwitches(installedPlugins), [installedPlugins]);
  const templates = useMemo<readonly SessionTemplateDocument[]>(
    () =>
      rawTemplates
        .filter((doc) => doc.source_plugin_id == null || !pluginIsListedOff(doc.source_plugin_id, installedPlugins))
        .map((doc) => enrichTemplateDocument(doc, agents, resolvedFlows)),
    [rawTemplates, agents, resolvedFlows, installedPlugins],
  );
  const firstTemplate = templates[0];
  const userPickedTemplateRef = useRef<boolean>(false);
  const userToggledYoloRef = useRef<boolean>(false);

  const initialMatchedProject =
    defaultProjectId !== undefined && defaultProjectId !== null
      ? projects.find(
          (p) => p.id === defaultProjectId && p.available !== false,
        )
      : undefined;

  const [projectId, setProjectId] = useState<string>(
    initialMatchedProject !== undefined ? initialMatchedProject.id : '',
  );
  const templateContextRef = useRef<{
    readonly agents: readonly AgentProfile[];
    readonly projects: readonly Project[];
    readonly projectId: string;
  }>({ agents, projects, projectId });
  useEffect(() => {
    templateContextRef.current = { agents, projects, projectId };
  }, [agents, projects, projectId]);

  const storeSpecs = useProjectStore((s) => s.specs);
  const userYolo = useAppSettingsStore((s) => s.settings.default_yolo ?? null);
  const initialMatchedSpec = defaultSpecId != null ? (propSpecs ?? storeSpecs).find((s) => s.id === defaultSpecId && s.status !== 'Archived') : undefined;
  const [title, setTitle] = useState<string>(initialMatchedSpec?.title ?? '');
  const [brief, setBrief] = useState<string>('');
  const [briefSourceMode, setBriefSourceMode] = useState<'brief' | 'spec'>(defaultSpecId != null ? 'spec' : 'brief');
  const [selectedSpecId, setSelectedSpecId] = useState<string>(defaultSpecId ?? '');
  const [selectedSpecVersion, setSelectedSpecVersion] = useState<number | null>(defaultSpecVersion ?? initialMatchedSpec?.current_version ?? null);
  const [skipSpecTurn, setSkipSpecTurn] = useState<boolean>(defaultSpecId != null);
  const [loadedSpecsByProject, setLoadedSpecsByProject] = useState<Readonly<Record<string, readonly ProjectSpecSummary[]>>>({});
  const [selectedTemplateId, setSelectedTemplateId] = useState<string>(
    firstTemplate !== undefined ? firstTemplate.template_id : CUSTOM_PRESET_ID,
  );
  const [selectedFlowId, setSelectedFlowId] = useState<FlowId | null>(
    firstTemplate !== undefined ? (firstTemplate.config.flow_id ?? null) : null,
  );
  const [yoloEnabled, setYoloEnabled] = useState<boolean>(
    () => seedYoloEnabled(initialMatchedProject?.settings?.yolo_defaults, firstTemplate?.config.yolo_default ?? false),
  );
  const [turns, setTurns] = useState<readonly EditableTurnDraft[]>(() =>
    firstTemplate !== undefined
      ? mapTemplateConfigToTurnDrafts(
          firstTemplate.config,
          agents,
          spec003Client,
        )
      : [buildCustomBlankTurnDraft()],
  );
  const [showImportTemplate, setShowImportTemplate] = useState<boolean>(false);
  const [importTemplateJson, setImportTemplateJson] = useState<string>('');
  const [importTemplateError, setImportTemplateError] = useState<string | null>(
    null,
  );
  const [importingTemplate, setImportingTemplate] = useState<boolean>(false);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const { t: tr, locale } = useI18n();
  const storeFolderBranches = useProjectStore((s) => s.folderBranchesById);
  const [checkedFolderIds, setCheckedFolderIds] = useState<ReadonlySet<string>>(() => defaultCheckedFolderIds(initialMatchedProject));
  const [targetBranchByFolderId, setTargetBranchByFolderId] = useState<Readonly<Record<string, string>>>(() => defaultBranchMap(initialMatchedProject));
  const [localBranchesByFolderId, setLocalBranchesByFolderId] = useState<Readonly<Record<string, readonly string[]>>>({});
  // "Where the work goes": the launch's own timing (none keeps the project's) and whether the block is open.
  const [timingOverride, setTimingOverride] = useState<DeliveryPolicy | null>(null);
  // Auto (the team sizes it) is sent as nothing.
  const [appetite, setAppetite] = useState<AppetiteChoice>('auto');
  const [workOpen, setWorkOpen] = useState<boolean>(false);
  const [branchErrorByFolderId, setBranchErrorByFolderId] = useState<Readonly<Record<string, string>>>({});
  const seededProjectIdRef = useRef<string>(initialMatchedProject?.id ?? '');
  const [flowLaunch, setFlowLaunch] = useState<boolean>(false);
  const [choices, setChoices] = useState<CreateSessionRequest>(EMPTY_CHOICES);
  const [attachments, setAttachments] = useState<readonly SessionAttachment[]>([]);
  const [preflight, setPreflight] = useState<SessionPreflightResponse | null>(null);
  // Why the daemon refused the checks of these choices (a 422), in its words.
  const [preflightRefusal, setPreflightRefusal] = useState<string | null>(null);
  const [showChange, setShowChange] = useState<boolean>(false);
  const [impactOpen, setImpactOpen] = useState<boolean>(false);
  const [launchError, setLaunchError] = useState<string | null>(null);
  // The fields a refused start named; the repeat part says its own at its field.
  const [launchFields, setLaunchFields] = useState<readonly FieldValidationError[]>([]);
  const [launchIdentityBlockers, setLaunchIdentityBlockers] = useState<readonly GitIdentityBlocker[]>([]);
  // Opening the form reads whether the disclaimer is accepted; unaccepted, it shows inline.
  const disclaimerView = useDisclaimerStore((s) => s.view);
  const needsDisclaimer = disclaimerView !== null && disclaimerView.status.status !== 'accepted';
  useEffect((): void => { void useDisclaimerStore.getState().load(); }, []);
  const seededLaunchRef = useRef<string>('');

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape' && !submitting && !impactOpen) {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [onClose, submitting, impactOpen]);

  useEffect(() => {
    if (
      spec003Client === undefined ||
      typeof spec003Client.listSessionTemplates !== 'function'
    ) {
      return undefined;
    }
    let cancelled = false;
    void spec003Client
      .listSessionTemplates()
      .then((fetched) => {
        if (cancelled || !Array.isArray(fetched)) {
          return;
        }
        setTemplatesLoadError(null);
        setRawTemplates(fetched);
        if (!userPickedTemplateRef.current) {
          const { agents: latestAgents, projects: latestProjects, projectId: latestProjectId } = templateContextRef.current;
          const activeProject = latestProjects.find(
            (p) => p.id === latestProjectId && p.available !== false,
          );
          const projectYolo = activeProject?.settings?.yolo_defaults;
          const first = fetched[0];
          if (first !== undefined) {
            setSelectedTemplateId(first.template_id);
            setSelectedFlowId(first.config.flow_id ?? null);
            if (!userToggledYoloRef.current) {
              setYoloEnabled(seedYoloEnabled(projectYolo, first.config.yolo_default));
            }
            setTurns(
              mapTemplateConfigToTurnDrafts(
                first.config,
                latestAgents,
                spec003Client,
              ),
            );
          } else {
            setSelectedTemplateId(CUSTOM_PRESET_ID);
            setSelectedFlowId(null);
            if (!userToggledYoloRef.current) {
              setYoloEnabled(seedYoloEnabled(projectYolo, false));
            }
            setTurns([buildCustomBlankTurnDraft()]);
          }
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setTemplatesLoadError(
            err instanceof Error && err.message.trim().length > 0
              ? err.message
              : translate(getLocale(), 'newSession.templatesFailed'),
          );
        }
      });
    return () => {
      cancelled = true;
    };
  }, [spec003Client]);

  const handleSelectTemplate = (doc: SessionTemplateDocument): void => {
    userPickedTemplateRef.current = true;
    setSelectedTemplateId(doc.template_id);
    setSelectedFlowId(doc.config.flow_id ?? null);
    if (!userToggledYoloRef.current) setYoloEnabled(seedYoloEnabled(chosenProject?.settings?.yolo_defaults, doc.config.yolo_default));
    setTurns(mapTemplateConfigToTurnDrafts(doc.config, agents, spec003Client));
  };

  const handleSelectCustom = (): void => {
    userPickedTemplateRef.current = true;
    setSelectedTemplateId(CUSTOM_PRESET_ID);
    setSelectedFlowId(null);
    if (!userToggledYoloRef.current) setYoloEnabled(seedYoloEnabled(chosenProject?.settings?.yolo_defaults, false));
    setTurns([buildCustomBlankTurnDraft()]);
  };

  const handleImportTemplate = async (): Promise<void> => {
    if (importingTemplate) {
      return;
    }
    const result = parseAndValidateSessionTemplateJson(
      importTemplateJson,
      agents,
      resolvedFlows,
    );
    if (!result.ok) {
      setImportTemplateError(result.errors.join(' '));
      return;
    }
    setImportTemplateError(null);

    let importedDoc = result.document;
    if (spec003Client !== undefined) {
      setImportingTemplate(true);
      try {
        importedDoc = await spec003Client.importSessionTemplate(
          result.document.config,
        );
      } catch (err: unknown) {
        setImportTemplateError(
          err instanceof Error && err.message.trim().length > 0
            ? err.message
            : tr('newSession.importFailed'),
        );
        return;
      } finally {
        setImportingTemplate(false);
      }
    }

    const enriched = enrichTemplateDocument(importedDoc, agents, resolvedFlows);
    setRawTemplates((prev) => [
      ...prev.filter((item) => item.template_id !== importedDoc.template_id),
      importedDoc,
    ]);
    handleSelectTemplate(enriched);
    setImportTemplateJson('');
    setShowImportTemplate(false);
  };

  const updateDraft = (
    key: string,
    patch: Partial<EditableTurnDraft>,
  ): void => {
    setTurns((prev) =>
      prev.map((item) => (item.key === key ? { ...item, ...patch } : item)),
    );
  };

  const addDraftTurn = (): void => {
    const nextIndex = turns.length + 1;
    const prevTitle = turns[turns.length - 1]?.title ?? 'Session brief';
    setTurns((prev) => [
      ...prev,
      {
        key: `turn-${String(Date.now())}-${String(nextIndex)}`,
        title: `Turn ${String(nextIndex)}`,
        round: 1,
        requires: prevTitle,
        requirement: 'Optional',
        expectedKind: 'Text',
        outputDescription: 'Optional output based on what is done',
        humanGate: false,
        loopLabel: '',
        agentNames: [],
      },
    ]);
  };

  const removeDraftTurn = (key: string): void => {
    setTurns((prev) => prev.filter((item) => item.key !== key));
  };

  const toggleTurnAgent = (turnKey: string, agentName: string): void => {
    setTurns((prev) =>
      prev.map((item) => {
        if (item.key !== turnKey) {
          return item;
        }
        const exists = item.agentNames.includes(agentName);
        return {
          ...item,
          agentNames: exists
            ? item.agentNames.filter((n) => n !== agentName)
            : [...item.agentNames, agentName],
        };
      }),
    );
  };

  const chosenProject = projects.find(
    (p) => p.id === projectId && p.available !== false,
  );
  const hasChosenProject = chosenProject !== undefined;
  const folderIdentity = useProjectIdentity(identityClient, chosenProject?.id ?? null);

  // Reads one folder's branches; a failed read is kept per folder so its picker can offer Retry.
  const readBranches = useCallback((folderId: string, isCancelled: () => boolean = () => false): void => {
    if (chosenProject === undefined) return;
    const chosenId = chosenProject.id;
    const listForProject = identityClient?.listFolderBranches;
    const fetchBranches = listFolderBranches ??
      (listForProject !== undefined ? (id: string): Promise<readonly string[]> => listForProject(chosenId, id) : undefined);
    if (fetchBranches === undefined) return;
    void fetchBranches(folderId)
      .then((b) => {
        if (isCancelled()) return;
        setLocalBranchesByFolderId((p) => ({ ...p, [folderId]: b }));
        setBranchErrorByFolderId(({ [folderId]: _cleared, ...rest }) => rest);
      })
      .catch((err: unknown) => { if (!isCancelled()) setBranchErrorByFolderId((p) => ({ ...p, [folderId]: branchReadError(err) })); });
  }, [chosenProject, listFolderBranches, identityClient]);

  useEffect(() => {
    if (chosenProject === undefined) return undefined;
    let cancelled = false;
    for (const f of chosenProject.linked_folders) {
      if (folderHasGit(f)) readBranches(f.id, () => cancelled);
    }
    return () => { cancelled = true; };
  }, [chosenProject, readBranches]);

  useEffect(() => {
    if (chosenProject === undefined || propSpecs !== undefined || spec002Client?.listProjectSpecs === undefined) return undefined;
    let cancelled = false;
    void spec002Client.listProjectSpecs(chosenProject.id, false).then((fetched) => {
      if (!cancelled && Array.isArray(fetched)) setLoadedSpecsByProject((prev) => ({ ...prev, [chosenProject.id]: fetched }));
    }).catch(() => undefined);
    return () => { cancelled = true; };
  }, [chosenProject, propSpecs, spec002Client]);

  const availableSpecs = useMemo<readonly ProjectSpecSummary[]>(() => {
    if (chosenProject === undefined) return [];
    const source = propSpecs ?? loadedSpecsByProject[chosenProject.id] ?? storeSpecs;
    return source.filter((spec) => spec.project_id === chosenProject.id && spec.status !== 'Archived');
  }, [chosenProject, propSpecs, loadedSpecsByProject, storeSpecs]);

  const selectedSpec = useMemo<ProjectSpecSummary | undefined>(
    () => availableSpecs.find((spec) => spec.id === selectedSpecId),
    [availableSpecs, selectedSpecId],
  );

  const selectedFlowProducesCode = useMemo<boolean>(() => {
    const flow = selectedFlowId !== null ? resolvedFlows.find((f) => f.id === selectedFlowId) : undefined;
    if (flow !== undefined) {
      if (!flowLaunch) return flowOutputsCode(flow, agents, chosenProject?.settings?.disabled_node_ids);
      const projOff = new Set<string>(chosenProject?.settings?.disabled_node_ids ?? []);
      const repOff = new Set<string>((preflight?.report.checks ?? []).filter((c) => c.id.startsWith('node_turned_off')).flatMap((c) => (c.node_id != null ? [c.node_id] : [])));
      const offIds = flow.nodes
        .filter((node) => {
          const override = choices.node_overrides?.find((o) => o.node_id === node.id)?.changes.enabled;
          if (override === true) return false;
          return override === false || choices.disabled_node_ids?.includes(node.id) === true || isFlowNodeDisabled(node) || projOff.has(node.id) || repOff.has(node.id);
        })
        .map((n) => n.id);
      return flowOutputsCode(flow, agents, offIds);
    }
    return turns.some((t) => (t.requirement !== 'None' && t.expectedKind === 'Code') || t.agentNames.some((n) => agents.find((a) => a.name === n)?.output_contract.kind === 'code'));
  }, [selectedFlowId, resolvedFlows, flowLaunch, choices, preflight, agents, chosenProject, turns]);

  const folderScopeError = useMemo<string | null>(() => {
    if (chosenProject === undefined) return null;
    const checked = chosenProject.linked_folders.filter((f) => checkedFolderIds.has(f.id));
    const missing = checked.find((f) => f.link_status === 'NotFound');
    if (missing !== undefined) return translate(locale, 'newSession.folderMissing', { label: missing.label });
    if (selectedFlowProducesCode && !checked.some(isWritableGitFolder)) return translate(locale, 'newSession.needsWritableGit');
    return null;
  }, [chosenProject, checkedFolderIds, selectedFlowProducesCode, locale]);

  const selectedTemplateDoc =
    templates.find((doc) => doc.template_id === selectedTemplateId) ?? null;
  const selectedFlow = selectedFlowId !== null ? resolvedFlows.find((f) => f.id === selectedFlowId) : undefined;
  // The pre-run estimate is of the chosen flow, or of the flow the chosen template names.
  const estimateFlowId = flowLaunch ? selectedFlowId : selectedTemplateDoc?.config.flow_id;
  // A session template a plugin contributes says so, quietly; the name falls back to the plugin id.
  const templateFromPlugin = selectedTemplateDoc !== null ? sessionTemplatePluginName(selectedTemplateDoc, installedPlugins) : null;
  const flowFromPlugin = flowLaunch && selectedFlow?.source_plugin_id != null ? pluginDisplayName(selectedFlow.source_plugin_id, installedPlugins) : null;
  const flowSteps = selectedFlow?.ui_meta?.turns ?? [];
  // Only a flow that plans cards or works card by card can be held to a size.
  const sizesTheFlow = flowSteps.some((s) => s.output_kind === 'Cards' || s.step_mode === 'per_card_loop');
  // One pre-run read per flow and project, for the estimate lines and the appetite minutes alike.
  const preRun = usePreRunEstimate(estimateClient, sizesTheFlow ? estimateFlowId ?? null : null, chosenProject?.id ?? null);
  const agentNodes = (selectedFlow?.nodes ?? []).filter((n) => 'Agent' in n.kind);
  const projectOffIds = new Set<string>(chosenProject?.settings?.disabled_node_ids ?? []);
  // The daemon's own set (flow < project < session) arrives as `node_turned_off` checks; it also
  // covers offs this form cannot see. The session's own switch always wins.
  const reportOffIds = new Set<string>((preflight?.report.checks ?? []).filter((c) => c.id.startsWith('node_turned_off')).flatMap((c) => (c.node_id != null ? [c.node_id] : [])));
  // Off because someone turned it off: the project, the daemon's report or this session.
  const isTurnedOff = (node: FlowNode): boolean => {
    const override = choices.node_overrides?.find((o) => o.node_id === node.id)?.changes.enabled;
    if (override === true) return false;
    return override === false || choices.disabled_node_ids?.includes(node.id) === true || projectOffIds.has(node.id) || reportOffIds.has(node.id);
  };
  const isNodeOff = (node: FlowNode): boolean =>
    isTurnedOff(node) || (isFlowNodeDisabled(node) && choices.node_overrides?.find((o) => o.node_id === node.id)?.changes.enabled !== true);
  // A node off only in the flow file is the flow's design: shown off, never asked about at Start.
  const offNodes = flowLaunch ? agentNodes.filter(isTurnedOff) : [];

  // The switches shown and launched: the chosen ones, else the project's, else the flow's
  // default, else the user's default; none while YOLO is off.
  const knownYolo = choices.yolo ?? chosenProject?.settings?.yolo ?? selectedFlow?.ui_meta?.default_yolo ??
    (userYolo !== null && isYoloOn(userYolo) ? userYolo : null);
  const yoloSwitches: YoloConfig = yoloEnabled ? knownYolo ?? {} : {};
  // A legacy "YOLO on" whose switches are not known here yet: the daemon puts the flow's
  // defaults in force.
  const yoloFlowDefaults = yoloEnabled && knownYolo === null;

  // What the block shows: the launch's own timing, else the project's, the template's or the last launch's.
  const shownTiming: DeliveryPolicy = timingOverride ?? chosenProject?.settings?.delivery_policy ??
    selectedTemplateDoc?.config.delivery_policy ?? choices.delivery_policy ?? 'AfterEachCard';
  const deliveryFolders = (chosenProject?.linked_folders ?? []).filter((f) => checkedFolderIds.has(f.id) && folderHasGit(f));

  const buildRequest = (project: Project): CreateSessionRequest => {
    const trimmedTitle = title.trim();
    const turnInputs: CreateSessionTurnInput[] = flowLaunch ? [] : turns
      .filter((t) => t.title.trim().length > 0)
      .map((t) => ({
        title: t.title.trim(),
        round: t.round,
        requires: t.requires.trim() || 'Workspace ready',
        output_spec: {
          requirement: t.requirement,
          expected_kind: t.requirement === 'None' ? null : t.expectedKind,
          description:
            t.requirement === 'None'
              ? t.outputDescription.trim() || 'No output expected'
              : t.outputDescription.trim(),
        },
        human_gate: t.humanGate,
        loop_label: t.loopLabel.trim().length > 0 ? t.loopLabel.trim() : null,
        agent_names: [...t.agentNames],
      }));

    const resolvedDeliveryPolicy: DeliveryPolicy | null =
      timingOverride ??
      project.settings?.delivery_policy ??
      selectedTemplateDoc?.config.delivery_policy ??
      null;
    const resolvedCommitAuthorMode: CommitAuthorMode | null =
      project.settings?.commit_author_mode ??
      selectedTemplateDoc?.config.commit_author_mode ??
      null;

    // Bindings carry each folder's default; a branch picked at launch goes in
    // `folder_target_branches`, which the daemon checks against the folder's branches.
    const defaults = defaultBranchMap(project);
    const folderBindings: SessionFolderBinding[] = project.linked_folders
      .filter((f) => checkedFolderIds.has(f.id))
      .map((f) => {
        const branch = (defaults[f.id] ?? '').trim();
        return { folder_id: f.id, target_branch: branch.length > 0 ? branch : null, session_branch: null };
      });
    const chosenTargets: Record<string, string> = {};
    for (const f of project.linked_folders) {
      const branch = (targetBranchByFolderId[f.id] ?? '').trim();
      if (checkedFolderIds.has(f.id) && folderHasGit(f) && branch.length > 0 && branch !== (defaults[f.id] ?? '').trim()) chosenTargets[f.id] = branch;
    }
    const { title: _title, brief: _brief, yolo_enabled: _yolo, turns: _turns, ...launchChoices } = choices;

    return {
      ...(flowLaunch ? { ...launchChoices, selected_folder_ids: [...checkedFolderIds] } : {}),
      ...(flowLaunch && attachments.length > 0 ? { attachments: [...attachments] } : {}),
      project_id: project.id,
      flow_id: selectedFlowId,
      project_name: project.name,
      title: trimmedTitle,
      brief: briefSourceMode === 'spec' && selectedSpec !== undefined ? brief.trim() || selectedSpec.title || trimmedTitle : brief.trim().length > 0 ? brief : trimmedTitle,
      // YOLO is on exactly while one of the switches shown is; they go with every launch.
      yolo_enabled: yoloFlowDefaults || isYoloOn(yoloSwitches),
      ...(isYoloOn(yoloSwitches) ? { yolo: yoloSwitches } : {}),
      turns: turnInputs,
      ...(briefSourceMode === 'spec' && selectedSpec !== undefined ? { spec_id: selectedSpec.id, spec_version: selectedSpecVersion ?? selectedSpec.current_version, skip_spec_turn: skipSpecTurn } : {}),
      ...(project.linked_folders.length > 0 || folderBindings.length > 0
        ? { folder_bindings: folderBindings }
        : {}),
      ...(Object.keys(chosenTargets).length > 0 ? { folder_target_branches: chosenTargets } : {}),
      ...(resolvedDeliveryPolicy !== null
        ? { delivery_policy: resolvedDeliveryPolicy }
        : {}),
      ...(resolvedCommitAuthorMode !== null
        ? { commit_author_mode: resolvedCommitAuthorMode }
        : {}),
      ...(sizesTheFlow && appetite !== 'auto' ? { appetite } : {}),
    };
  };

  const launchReq = flowLaunch && chosenProject !== undefined && selectedFlowId !== null ? buildRequest(chosenProject) : null;
  const preflightKey = launchReq === null ? '' : JSON.stringify({ ...launchReq, title: '', brief: '', named_inputs: null, attachments: null });

  // A given value is being typed: the next checks wait for a pause instead of running per letter.
  const givenTypedRef = useRef<boolean>(false);
  const launchReqRef = useRef<CreateSessionRequest | null>(null);
  useEffect(() => {
    launchReqRef.current = launchReq;
  }, [launchReq, launchReqRef]);

  /**
   * The checks of `req`: the daemon's answer, or its refusal (a 422, in its words), which takes
   * the place of the answer before it. `null` when nothing new is known (no daemon, or it could
   * not be reached). The caller applies it, so an answer that came too late is dropped.
   */
  const runChecks = useCallback((req: CreateSessionRequest): Promise<CheckOutcome | null> => {
    const client = spec003Client ?? useSessionStore.getState().client;
    if (client?.preflightSession === undefined) return Promise.resolve(null);
    return client.preflightSession(req).then(
      (answer): CheckOutcome => ({ answer, refusal: null }),
      (err: unknown): CheckOutcome | null => (err instanceof Spec002ApiError && err.status === 422
        ? { answer: null, refusal: err.fields.length > 0 ? err.fields.map((f) => f.message).join(' ') : err.detail }
        : null),
    );
  }, [spec003Client]);

  // Checks run again whenever a launch choice changes; typed entry inputs do not re-run them, and
  // a typed given value re-runs them once typing pauses. An answer a newer change replaced is dropped.
  useEffect(() => {
    const typed = givenTypedRef.current;
    givenTypedRef.current = false;
    const current = launchReqRef.current;
    if (preflightKey.length === 0 || current === null) return undefined;
    // Checks never need the files themselves.
    const { attachments: _files, ...req } = current;
    let cancelled = false;
    const seedKey = `${req.project_id ?? ''}:${req.flow_id ?? ''}`;
    const check = (): void => { void runChecks(req).then((checked) => {
      if (cancelled || checked === null) return;
      setPreflight(checked.answer);
      setPreflightRefusal(checked.refusal);
      const res = checked.answer;
      if (res === null || seededLaunchRef.current === seedKey) return;
      seededLaunchRef.current = seedKey;
      // The choices of the latest session of this project and flow are the starting point.
      const d = res.defaults;
      setChoices((c) => ({
        ...c,
        input_is_spec: d.input_is_spec ?? null,
        cards_by: d.cards_by ?? null,
        max_rounds: d.max_rounds ?? null,
        named_inputs: d.named_inputs ?? null,
        node_overrides: d.node_overrides ?? null,
        disabled_node_ids: d.disabled_node_ids ?? null,
        // Switches the person set stay when the project or the flow changes.
        yolo: (userToggledYoloRef.current ? c.yolo : d.yolo) ?? null,
      }));
      if (d.delivery_policy != null && !userToggledYoloRef.current) setYoloEnabled(d.yolo_enabled);
      if (d.selected_folder_ids != null) setCheckedFolderIds(new Set(d.selected_folder_ids));
    }); };
    const timer = typed ? setTimeout(check, GIVEN_RECHECK_DELAY_MS) : null;
    if (timer === null) check();
    return () => {
      cancelled = true;
      if (timer !== null) clearTimeout(timer);
    };
  }, [preflightKey, runChecks, launchReqRef]);

  // What a launch carries over, as the daemon does: the step pauses (never the cards) of the
  // latest session a person started of this project and flow.
  const knownSessions = useSessionStore((s) => s.sessions);
  const carriedPauses = knownSessions
    .filter((s) => s.project_id === chosenProject?.id && s.flow_id === selectedFlowId && s.trigger_attribution == null)
    .reduce<Session | null>((latest, s) => (latest === null || s.created_at_utc_ms > latest.created_at_utc_ms ? s : latest), null)
    ?.breakpoints?.filter((t) => t.target === 'node').length ?? 0;
  const inputFields = extractInputFields(preflight?.inputs ?? [], choices.named_inputs).filter((f) => f.mediaKind !== 'Workspace');
  const hasSpecStep = flowSteps.some((s) => s.skippable_when === 'input_is_spec');
  const hasCardsStep = flowSteps.some((s) => s.skippable_when === 'user_authored_cards' || s.output_kind === 'Cards');
  const launchSummary = launchReq !== null ? formatLaunchSummary(launchReq, preflight?.report ?? null, new Map(flowSteps.map((s) => [s.id, s.title])), selectedFlow?.ui_meta?.repeat ?? null, locale) : [];
  const impactEffects: DisabledNodeEffect[] = offNodes.map((node) => {
    const found = preflight?.report.checks.find((c) => c.node_id === node.id && c.id.startsWith('node_turned_off'));
    return {
      node_id: node.id,
      severity: found !== undefined ? IMPACT_BY_STATUS[found.status] : 'changes_flow',
      summary: found?.summary ?? `${node.label} is off for this session.`,
      affected_downstream: [],
      validation_errors: [],
    };
  });
  // A code flow cannot start while a writable Git folder has no identity (never asked of other flows).
  const missingIdentity = blockersFromPreflight(preflight?.missing_git_identity?.filter((m) => checkedFolderIds.has(m.folder_id)));
  const recheckIdentity = (): void => {
    folderIdentity.checkAgain();
    if (launchReq === null) return;
    const { attachments: _files, ...req } = launchReq;
    void runChecks(req).then((checked) => {
      if (checked === null) return;
      setPreflight(checked.answer);
      setPreflightRefusal(checked.refusal);
    });
  };
  // A repeat the form already refuses (too many rounds, too long a wait) never starts.
  const repeatRefused = launchReq !== null && !flowSteps.some((s) => s.step_mode === 'per_card_loop') &&
    repeatProblems(launchRepeat(launchReq, selectedFlow?.ui_meta?.repeat ?? null), false).length > 0;
  const cannotStart = submitting || needsDisclaimer || !hasChosenProject || title.trim().length === 0 || folderScopeError !== null || (briefSourceMode === 'spec' && selectedSpec === undefined) || (launchReq !== null && preflight?.report.can_launch === false) || (launchReq !== null && missingIdentity.length > 0) || repeatRefused || (launchReq !== null && preflightRefusal !== null);

  const launch = async (req: CreateSessionRequest): Promise<void> => {
    setSubmitting(true);
    setLaunchError(null);
    setLaunchIdentityBlockers([]);
    setLaunchFields([]);
    try {
      const created = await useSessionStore.getState().createSession(req, spec003Client);
      onCreated(created);
      onClose();
    } catch (err: unknown) {
      // Refused for the disclaimer: read it again so the panel shows, keeping the form as it is.
      // Without a panel to show (the text could not be read), the refusal is said in words.
      const refused = isDisclaimerRequired(err);
      if (refused) await useDisclaimerStore.getState().load();
      const latest = useDisclaimerStore.getState().view;
      const fields = err instanceof Spec002ApiError ? err.fields : [];
      const atRepeat = fields.length > 0 && fields.every((f) => isRepeatField(f.field));
      setLaunchFields(fields);
      if (atRepeat) setShowChange(true);
      else if (!refused || latest === null || latest.status.status === 'accepted') setLaunchError(err instanceof Error && err.message.length > 0 ? err.message : tr('newSession.startFailed'));
      setLaunchIdentityBlockers(gitIdentityBlockers(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleSubmit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    if (cannotStart || chosenProject === undefined) return;
    if (offNodes.length > 0) {
      setImpactOpen(true);
      return;
    }
    void launch(buildRequest(chosenProject));
  };

  const resetLaunch = (): void => {
    setChoices(EMPTY_CHOICES);
    setPreflight(null);
    setPreflightRefusal(null);
    seededLaunchRef.current = '';
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
      onClick={(event): void => {
        if (event.target === event.currentTarget && !submitting) {
          onClose();
        }
      }}
    >
      <div
        {...part('dialog', { state: 'open' })}
        role="dialog"
        aria-modal="true"
        aria-labelledby="new-session-modal-title"
        data-testid="new-session-modal"
        className="flex max-h-[90vh] w-full max-w-3xl flex-col rounded-xl border border-border bg-popover text-popover-foreground shadow-pop"
      >
        <div className="flex items-start justify-between gap-4 border-b border-border px-5 py-4">
          <div>
            <h2
              id="new-session-modal-title"
              className="text-sm font-semibold tracking-tight text-popover-foreground"
            >
              {tr('newSession.title')}
            </h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {tr('newSession.subtitle')}
            </p>
          </div>
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={onClose}
            disabled={submitting}
            ariaLabel={tr('newSession.close')}
          >
            <Icon name="x" className="size-4" />
          </Button>
        </div>

        <form
          onSubmit={handleSubmit}
          className="flex min-h-0 flex-1 flex-col"
        >
          <div className="flex-1 space-y-6 overflow-y-auto px-5 py-5">
            <div className="space-y-3">
              <div className="grid grid-cols-3 gap-3">
                <label className="block">
                  <span className={LABEL_CLASS}>{tr('newSession.project')}</span>
                  <select
                    {...part('field')}
                    data-testid="new-session-project"
                    value={projectId}
                    onChange={(e) => {
                      const nextId = e.target.value;
                      setProjectId(nextId);
                      setSelectedSpecId('');
                      setSelectedSpecVersion(null);
                      resetLaunch();
                      const matched = projects.find(
                        (p) => p.id === nextId && p.available !== false,
                      );
                      if (matched !== undefined && seededProjectIdRef.current !== matched.id) {
                        seededProjectIdRef.current = matched.id;
                        setCheckedFolderIds(defaultCheckedFolderIds(matched));
                        setTargetBranchByFolderId(defaultBranchMap(matched));
                      }
                      if (
                        !userToggledYoloRef.current &&
                        matched?.settings?.yolo_defaults !== undefined &&
                        matched.settings.yolo_defaults !== null
                      ) {
                        setYoloEnabled(matched.settings.yolo_defaults);
                      }
                    }}
                    className={`${FIELD_CLASS} mt-1 w-full`}
                  >
                    <option value="">{tr('newSession.chooseProject')}</option>
                    {projects.map((p) => (
                      <option
                        key={p.id}
                        value={p.id}
                        disabled={p.available === false}
                      >
                        {p.available === false
                          ? `${p.name} — ${tr('newSession.folderUnavailable')}`
                          : p.name}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="col-span-2 block">
                  <span className={LABEL_CLASS}>{tr('newSession.sessionTitle')}</span>
                  <input
                    {...part('field')}
                    type="text"
                    required
                    data-testid="new-session-title"
                    value={title}
                    onChange={(e) => {
                      setTitle(e.target.value);
                    }}
                    placeholder={tr('newSession.titlePlaceholder')}
                    className={`${FIELD_CLASS} mt-1 w-full`}
                  />
                </label>
              </div>

              <div className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className={LABEL_CLASS}>{`${tr('newSession.spec')} / `}<TermHint term="brief" /></span>
                  <div {...part('toggle-group')} role="group" aria-label={tr('newSession.briefSource')} className="inline-flex rounded-md border border-border bg-muted p-0.5">
                    <button {...part('toggle-item', { state: { pressed: briefSourceMode === 'brief' } })} type="button" data-testid="new-session-brief-mode-typed" aria-pressed={briefSourceMode === 'brief'} onClick={() => setBriefSourceMode('brief')} className={briefSourceMode === 'brief' ? 'rounded-sm bg-card px-2 py-0.5 text-2xs font-medium text-foreground shadow-xs' : 'cursor-pointer rounded-sm px-2 py-0.5 text-2xs text-muted-foreground transition-colors hover:text-foreground'}>{tr('newSession.typedBrief')}</button>
                    <button {...part('toggle-item', { state: { pressed: briefSourceMode === 'spec' } })} type="button" data-testid="new-session-brief-mode-spec" aria-pressed={briefSourceMode === 'spec'} onClick={() => { setBriefSourceMode('spec'); if (selectedSpecId.length > 0) setSkipSpecTurn(true); }} className={briefSourceMode === 'spec' ? 'rounded-sm bg-card px-2 py-0.5 text-2xs font-medium text-foreground shadow-xs' : 'cursor-pointer rounded-sm px-2 py-0.5 text-2xs text-muted-foreground transition-colors hover:text-foreground'}>{tr('newSession.linkSpec')}</button>
                  </div>
                </div>
                {briefSourceMode === 'brief' ? (
                  <textarea {...part('field')} rows={2} aria-label={`${tr('newSession.spec')} / ${tr('glossary.brief.label')}`} data-testid="new-session-brief" value={brief} onChange={(e) => setBrief(e.target.value)} placeholder={tr('newSession.briefPlaceholder')} className={`${FIELD_CLASS} h-auto w-full py-2`} />
                ) : (
                  <div {...part('panel')} className="space-y-2 rounded-md border border-border bg-card p-3">
                    {availableSpecs.length === 0 ? (
                      <p data-testid="new-session-specs-empty" className="text-xs text-muted-foreground">{tr('newSession.noSpecs')}</p>
                    ) : (
                      <select {...part('field')} aria-label={tr('newSession.projectSpec')} data-testid="new-session-spec-select" value={selectedSpecId} onChange={(e) => { const nextId = e.target.value; setSelectedSpecId(nextId); const matched = availableSpecs.find((s) => s.id === nextId); setSelectedSpecVersion(matched?.current_version ?? null); if (nextId.length > 0) setSkipSpecTurn(true); }} className={`${FIELD_CLASS} w-full`}>
                        <option value="">{tr('newSession.chooseSpec')}</option>
                        {availableSpecs.map((spec) => <option key={spec.id} value={spec.id}>{`${spec.title} · v${String(spec.current_version)} (${spec.status})`}</option>)}
                      </select>
                    )}
                    {selectedSpec !== undefined ? (
                      <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
                        <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-foreground">
                          <input {...part('checkbox', { state: { checked: skipSpecTurn } })} type="checkbox" data-testid="new-session-skip-spec-turn" checked={skipSpecTurn} onChange={(e) => setSkipSpecTurn(e.target.checked)} className="size-3.5 accent-primary" />
                          <span>{tr('newSession.skipSpecStep')}</span>
                        </label>
                        <span className="text-2xs tabular-nums text-muted-foreground">{tr('newSession.linkedVersion', { version: selectedSpecVersion ?? selectedSpec.current_version, status: selectedSpec.status })}</span>
                      </div>
                    ) : null}
                  </div>
                )}
              </div>

              {flowLaunch ? (
              <div className="flex flex-wrap items-center gap-1.5">
                <label className="inline-flex cursor-pointer items-center gap-1 text-2xs text-muted-foreground transition-colors hover:text-foreground">
                  <Icon name="paperclip" className="size-3" aria-hidden="true" />
                  {tr('newSession.attach')}
                  <input
                    {...part('field')}
                    type="file"
                    multiple
                    data-testid="new-session-attach"
                    className="sr-only"
                    onChange={(e) => {
                      const files = Array.from(e.target.files ?? []);
                      e.target.value = '';
                      const refused = attachmentLimitError(attachments.length, files);
                      setLaunchError(refused);
                      if (refused !== null) return;
                      void Promise.all(files.map(readAttachment))
                        .then((added) => setAttachments((prev) => [...prev, ...added]))
                        .catch(() => undefined);
                    }}
                  />
                </label>
                {attachments.map((a, idx) => (
                  <span {...part('chip')} key={`${a.name}-${String(idx)}`} data-testid="new-session-attachment" className="inline-flex items-center gap-1 rounded-sm bg-secondary py-0.5 pr-1 pl-2 text-2xs text-secondary-foreground">
                    {a.name}
                    <button {...part('button', { variant: 'ghost', size: 'icon-sm' })} type="button" aria-label={tr('ui.attachment.remove', { name: a.name })} onClick={() => setAttachments((prev) => prev.filter((_, i) => i !== idx))} className="inline-flex cursor-pointer items-center text-muted-foreground transition-colors hover:text-foreground">
                      <Icon name="x" className="size-2.5" aria-hidden="true" />
                    </button>
                  </span>
                ))}
              </div>
              ) : null}

              <label className="block">
                <span className={LABEL_CLASS}>{tr('glossary.flow.label')}</span>
                <select
                  {...part('field')}
                  data-testid="new-session-flow-select"
                  value={flowLaunch && selectedFlowId !== null ? selectedFlowId : ''}
                  onChange={(e) => {
                    const nextId = e.target.value;
                    userPickedTemplateRef.current = true;
                    setFlowLaunch(nextId.length > 0);
                    setSelectedFlowId(nextId.length > 0 ? nextId : (selectedTemplateDoc?.config.flow_id ?? null));
                    resetLaunch();
                  }}
                  className={`${FIELD_CLASS} mt-1 w-full`}
                >
                  <option value="">{tr('newSession.turnsFromTemplate')}</option>
                  {resolvedFlows.map((f) => (
                    <option key={f.id} value={f.id}>{f.name}</option>
                  ))}
                </select>
                {flowFromPlugin !== null ? (
                  <span data-testid="new-session-flow-source" className="mt-1 block text-2xs text-muted-foreground">{tr('newSession.fromPlugin', { name: flowFromPlugin })}</span>
                ) : null}
              </label>
              {sizesTheFlow ? <AppetiteChoiceField value={appetite} onChange={setAppetite} preRun={preRun} /> : null}
              {/* Only a flow with a per-card step has cards to estimate: no reserved space for the others. */}
              {preRun !== null && flowSteps.some((s) => s.step_mode === 'per_card_loop') ? <PreRunEstimate answer={preRun} /> : null}
            </div>

            {flowLaunch ? (
              <section className="space-y-3" data-testid="new-session-flow-launch">
                {inputFields.map((field) => (
                  <label key={field.nodeId} className="block">
                    <span className={LABEL_CLASS}>{field.name}</span>
                    <textarea
                      {...part('field')}
                      rows={2}
                      data-testid={`new-session-input-${field.nodeId}`}
                      value={field.value}
                      onChange={(e) => {
                        const value = e.target.value;
                        setChoices((c) => ({ ...c, named_inputs: { ...(c.named_inputs ?? {}), [field.nodeId]: value } }));
                      }}
                      className={`${FIELD_CLASS} mt-1 h-auto w-full py-2`}
                    />
                  </label>
                ))}
                {hasSpecStep || hasCardsStep ? (
                  <div className="flex flex-wrap gap-4 text-xs text-foreground">
                    {hasSpecStep ? (
                      <label className="inline-flex cursor-pointer items-center gap-2">
                        <input {...part('checkbox', { state: { checked: choices.input_is_spec === true } })} type="checkbox" data-testid="new-session-input-is-spec" checked={choices.input_is_spec === true} onChange={(e) => { const on = e.target.checked; setChoices((c) => ({ ...c, input_is_spec: on })); }} className="size-3.5 accent-primary" />
                        {tr('newSession.briefIsSpec')}
                      </label>
                    ) : null}
                    {hasCardsStep ? (
                      <label className="inline-flex cursor-pointer items-center gap-2">
                        <input {...part('checkbox', { state: { checked: choices.cards_by === 'user' } })} type="checkbox" data-testid="new-session-cards-by-user" checked={choices.cards_by === 'user'} onChange={(e) => { const by: CardsBy = e.target.checked ? 'user' : 'agents'; setChoices((c) => ({ ...c, cards_by: by })); }} className="size-3.5 accent-primary" />
                        {tr('newSession.iWriteCards')}
                      </label>
                    ) : null}
                  </div>
                ) : null}
                <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-foreground" title={tr('newSession.reusePausesHint')}>
                  <input {...part('checkbox', { state: { checked: choices.carry_over_breakpoints !== false } })} type="checkbox" data-testid="new-session-reuse-breakpoints" checked={choices.carry_over_breakpoints !== false} onChange={(e) => { const on = e.target.checked; setChoices((c) => ({ ...c, carry_over_breakpoints: on })); }} className="size-3.5 accent-primary" />
                  {tr('newSession.reusePauses')}
                  {carriedPauses > 0 ? <span className="tabular-nums text-muted-foreground">{`· ${String(carriedPauses)}`}</span> : null}
                </label>
                {missingIdentity.length > 0 ? (
                  <Alert variant="warning" testId="new-session-missing-git-identity">
                    <AlertTitle>{tr('newSession.gitIdentity')}</AlertTitle>
                    <AlertDescription>
                      <IdentityBlockerList blockers={missingIdentity} testId="new-session-missing-git-identity-list" />
                      <Button variant="ghost" size="xs" testId="new-session-identity-check" onClick={recheckIdentity}>{tr('newSession.checkAgain')}</Button>
                    </AlertDescription>
                  </Alert>
                ) : null}
                {preflightRefusal !== null ? (
                  <Alert variant="destructive" testId="new-session-preflight-refused">
                    <AlertTitle>{tr('newSession.cannotStart')}</AlertTitle>
                    <AlertDescription>{preflightRefusal}</AlertDescription>
                  </Alert>
                ) : null}
                {(preflight?.report.checks ?? []).filter((c) => c.status !== 'Pass' && !isStartAvailabilityCheck(c)).map((c) => (
                  <Alert key={c.id} variant={c.status === 'Fail' ? 'destructive' : 'warning'} testId={`new-session-preflight-${c.id}`}>
                    <AlertTitle>{c.summary}</AlertTitle>
                    {c.remediation != null ? <AlertDescription>{c.remediation}</AlertDescription> : null}
                  </Alert>
                ))}
                {selectedFlow !== undefined ? (
                  <StudioLaunchReadiness
                    flow={selectedFlow} flows={resolvedFlows} agents={agents} choices={choices} report={preflight?.report ?? null}
                    onGivenChange={(given, typed): void => { givenTypedRef.current = typed; setChoices((c) => ({ ...c, given_values: given })); }}
                  />
                ) : null}
                {selectedFlow !== undefined ? <SubFlowLaunchPreview flow={selectedFlow} flows={resolvedFlows} /> : null}
                <div className="flex items-start justify-between gap-3">
                  <p data-testid="new-session-launch-summary" className="text-xs text-muted-foreground">{launchSummary.join(' ')}</p>
                  <Button variant="ghost" size="sm" testId="new-session-change-toggle" ariaPressed={showChange} onClick={() => setShowChange((prev) => !prev)}>
                    {tr('newSession.change')}
                    <Icon name="chevron-down" />
                  </Button>
                </div>
                {showChange ? (
                  <div data-testid="new-session-change-panel" className="space-y-2 border-t border-border pt-3">
                    <RepeatLaunchSection key={selectedFlowId ?? ''} flow={selectedFlow} choices={choices} errors={launchFields} onChange={(update) => { setLaunchFields([]); setChoices(update); }} />
                    {agentNodes.map((node) => {
                      const sessionOv = choices.node_overrides?.find((o) => o.node_id === node.id)?.changes;
                      const flowOv = ('Agent' in node.kind ? node.kind.Agent.overrides : null) ?? node.ui_meta?.override_patch ?? null;
                      const matchedAgent = 'Agent' in node.kind && node.kind.Agent.agent_id != null
                        ? agents.find((a) => a.id === ('Agent' in node.kind ? node.kind.Agent.agent_id : null))
                        : undefined;
                      return (
                        <div key={node.id} className="space-y-1.5">
                          <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
                            <input {...part('checkbox', { state: { checked: !isNodeOff(node) } })} type="checkbox" data-testid={`new-session-node-${node.id}`} checked={!isNodeOff(node)} onChange={(e) => { const on = e.target.checked; setChoices((c) => setNodeEnabled(c, node.id, on, isFlowNodeDisabled(node))); }} className="size-3.5 accent-primary" />
                            {node.label}
                          </label>
                          {activeSwitches.map(({ pluginId, switchDef }) => {
                            const sVal = getPluginSwitchValue(sessionOv?.plugins, pluginId, switchDef.id);
                            const fVal = getPluginSwitchValue(flowOv?.plugins, pluginId, switchDef.id);
                            const aVal = getPluginSwitchValue(matchedAgent?.ui_meta?.plugins, pluginId, switchDef.id);
                            const layer: OverrideLayer = sVal !== undefined ? 'session' : fVal !== undefined ? 'flow_node' : 'agent';
                            const val = sVal ?? fVal ?? aVal ?? (switchDef.default_on === true);
                            const slug = `${pluginId}-${switchDef.id}`;
                            return (
                              <div key={slug} className="flex items-center justify-between gap-2 pl-5 text-xs">
                                <label className="flex cursor-pointer items-center gap-2 text-foreground">
                                  <input {...part('checkbox', { state: { checked: val } })} type="checkbox" data-testid={`new-session-node-switch-${slug}-${node.id}`} checked={val} onChange={(e) => { const on = e.currentTarget.checked; setChoices((c) => setSessionNodeSwitch(c, node.id, pluginId, switchDef.id, on)); }} className="size-3.5 accent-primary" />
                                  <span>{switchDef.label}</span>
                                </label>
                                <div className="flex items-center gap-1.5">
                                  <Badge variant="outline" testId={`new-session-node-switch-${slug}-provenance-${node.id}`}>{formatOverrideLayerLabel(layer)}</Badge>
                                  {layer === 'session' ? (
                                    <Button type="button" variant="link" size="xs" testId={`new-session-node-switch-${slug}-reset-${node.id}`} onClick={(): void => { setChoices((c) => setSessionNodeSwitch(c, node.id, pluginId, switchDef.id, null)); }} className="h-auto px-0 py-0 text-2xs">
                                      <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{tr('ui.setting.reset')}</span>
                                    </Button>
                                  ) : null}
                                </div>
                              </div>
                            );
                          })}
                          <AssetOutputPathOverride
                            id={`new-session-node-output-path-${node.id}`} className="pl-5" boundLayer="session" agent={matchedAgent}
                            flowNode={flowOv} projectId={chosenProject?.id} session={sessionOv} folderClient={spec002Client}
                            folders={chosenProject?.linked_folders.filter((f) => checkedFolderIds.has(f.id))}
                            onChange={(next): void => {
                              setChoices((c) => {
                                const others = (c.node_overrides ?? []).filter((o) => o.node_id !== node.id);
                                const changes = withOutputPath(c.node_overrides?.find((o) => o.node_id === node.id)?.changes, next);
                                return { ...c, node_overrides: changes !== null ? [...others, { node_id: node.id, changes }] : others };
                              });
                            }}
                          />
                        </div>
                      );
                    })}
                  </div>
                ) : null}
              </section>
            ) : (
            <section className="space-y-2">
              <SectionHeading
                title={tr('newSession.template')}
                actions={
                  <Button
                    variant="ghost"
                    size="sm"
                    testId="new-session-import-template-toggle"
                    ariaPressed={showImportTemplate}
                    onClick={() => {
                      setShowImportTemplate((prev) => !prev);
                      setImportTemplateError(null);
                    }}
                  >
                    <Icon name="file-up" />
                    {tr('newSession.importTemplateJson')}
                  </Button>
                }
              />
              <div className="flex flex-wrap items-center gap-2">
                <select
                  {...part('field')}
                  aria-label={tr('newSession.sessionTemplate')}
                  data-testid="new-session-template-select"
                  value={selectedTemplateId}
                  onChange={(event): void => {
                    const nextId = event.target.value;
                    if (nextId === CUSTOM_PRESET_ID) {
                      handleSelectCustom();
                      return;
                    }
                    const matched = templates.find(
                      (doc) => doc.template_id === nextId,
                    );
                    if (matched !== undefined) {
                      handleSelectTemplate(matched);
                    }
                  }}
                  className={`${FIELD_CLASS} min-w-[240px] flex-1`}
                >
                  {templates.map((doc) => (
                    <option key={doc.template_id} value={doc.template_id}>
                      {doc.config.name}
                    </option>
                  ))}
                  <option value={CUSTOM_PRESET_ID}>{tr('newSession.custom')}</option>
                </select>
                {templateFromPlugin !== null ? (
                  <span data-testid="new-session-template-source" className="text-2xs text-muted-foreground">{tr('newSession.fromPlugin', { name: templateFromPlugin })}</span>
                ) : null}
                {selectedTemplateDoc !== null &&
                selectedTemplateDoc.has_cards_contract ? (
                  <span
                    data-testid={`new-session-template-kanban-${selectedTemplateDoc.template_id}`}
                    className="inline-flex h-7 shrink-0 items-center gap-1 rounded-md bg-status-running/14 px-2 text-2xs font-medium text-status-running"
                  >
                    <Icon name="kanban" className="size-3" aria-hidden="true" />
                    <span>{tr('newSession.kanban')}</span>
                  </span>
                ) : null}
              </div>

              {templatesLoadError !== null ? (
                <div
                  data-testid="new-session-templates-error"
                  className="flex items-center gap-1.5 text-2xs text-status-error"
                >
                  <Icon name="alert-triangle" className="size-3.5 shrink-0" />
                  <span>{templatesLoadError}</span>
                </div>
              ) : null}

              {showImportTemplate ? (
                <div className="space-y-2 pt-1">
                  <textarea
                    {...part('field')}
                    rows={4}
                    data-testid="new-session-import-template-input"
                    aria-label={tr('newSession.templateJson')}
                    value={importTemplateJson}
                    onChange={(e) => {
                      setImportTemplateJson(e.target.value);
                    }}
                    placeholder='Paste SessionTemplateConfigFile JSON ({"schema_version":1,"template_id":"tpl_custom","name":"...",...})'
                    className={`${FIELD_CLASS} h-auto w-full py-2 font-mono text-2xs`}
                  />
                  <div className="flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      {importTemplateError !== null ? (
                        <div
                          data-testid="new-session-import-template-error"
                          className="flex items-center gap-1.5 text-2xs text-status-error"
                        >
                          <Icon name="alert-triangle" className="size-3.5 shrink-0" />
                          <span>{importTemplateError}</span>
                        </div>
                      ) : null}
                    </div>
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={importingTemplate}
                      testId="new-session-import-template-submit"
                      onClick={(): void => {
                        void handleImportTemplate();
                      }}
                    >
                      {tr('newSession.importTemplate')}
                    </Button>
                  </div>
                </div>
              ) : null}
            </section>
            )}

            <section className="space-y-2" data-testid="new-session-folder-scope">
              <SectionHeading
                title={tr(selectedFlowProducesCode ? 'newSession.linkedFolders' : 'newSession.readFolders')}
                count={chosenProject?.linked_folders.length ?? 0}
              />
              {chosenProject === undefined ? (
                <p className="text-2xs text-muted-foreground">
                  {tr(selectedFlowProducesCode ? 'newSession.chooseProjectBranches' : 'newSession.chooseProjectFolders')}
                </p>
              ) : chosenProject.linked_folders.length === 0 ? (
                <p data-testid="new-session-folders-empty" className="text-2xs text-muted-foreground">{tr('newSession.noFolders')}</p>
              ) : (
                <div className="space-y-1.5">
                  {chosenProject.linked_folders.map((folder) => {
                    const checked = checkedFolderIds.has(folder.id);
                    const isGit = folder.is_git_repo !== false && folder.link_status !== 'NonGit';
                    return (
                      <div {...part('row')} key={folder.id} data-testid={`new-session-folder-row-${folder.id}`} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-1.5 text-xs">
                        <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2">
                          <input {...part('checkbox', { state: { checked } })} type="checkbox" data-testid={`new-session-folder-check-${folder.id}`} checked={checked} className="size-3.5 accent-primary" onChange={(e) => {
                            const nextChecked = e.target.checked;
                            setCheckedFolderIds((prev) => { const n = new Set(prev); if (nextChecked) n.add(folder.id); else n.delete(folder.id); return n; });
                          }} />
                          <Icon name="folder" className="size-3.5 shrink-0 text-muted-foreground" />
                          <span className="truncate font-medium text-foreground">{folder.label}</span>
                          <span {...part('badge', { tone: 'neutral' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-3xs text-secondary-foreground">{folder.access}</span>
                          {folder.link_status && folder.link_status !== 'Ready' ? (
                            <span data-testid={`new-session-folder-status-${folder.id}`} className={folder.link_status === 'NotFound' || folder.link_status === 'NotWritable' ? 'rounded-sm bg-status-error/14 px-1.5 py-0.5 text-3xs text-status-error' : 'rounded-sm bg-status-warning/14 px-1.5 py-0.5 text-3xs text-status-warning'}>
                              {folder.link_status}
                            </span>
                          ) : null}
                          {isGit && checked && folder.access === 'ReadWrite' ? (() => {
                            const reading = folderIdentity.overview?.folders.find((f) => f.folder_id === folder.id)?.reading ?? null;
                            return reading !== null ? (
                              <span data-testid={`new-session-folder-identity-${folder.id}`} title={tr('newSession.mergesCommittedAs', { identity: formatGitIdentity(reading), source: reading.source })} className="truncate text-2xs text-muted-foreground">{tr('newSession.mergesAs', { identity: formatGitIdentity(reading) })}</span>
                            ) : null;
                          })() : null}
                        </label>
                      </div>
                    );
                  })}
                </div>
              )}
              {folderScopeError !== null ? (
                <div data-testid="new-session-folder-scope-error" className="flex items-center gap-1.5 text-2xs text-status-error">
                  <Icon name="alert-triangle" className="size-3.5 shrink-0" /><span>{folderScopeError}</span>
                </div>
              ) : null}
            </section>

            {chosenProject !== undefined && selectedFlowProducesCode ? (
              <section className="space-y-1.5" data-testid="new-session-delivery">
                <button
                  {...part('row')}
                  type="button"
                  aria-expanded={workOpen}
                  data-testid="new-session-delivery-toggle"
                  onClick={(): void => setWorkOpen((o) => !o)}
                  className="flex w-full items-center gap-2 rounded-md px-1 py-1 text-left text-xs transition-colors hover:bg-accent"
                >
                  <span className="shrink-0 font-medium text-foreground">{tr('newSession.whereWorkGoes')}</span>
                  <span data-testid="new-session-delivery-summary" className="min-w-0 flex-1 truncate text-muted-foreground">
                    {[
                      deliveryTimingLabel(shownTiming),
                      ...deliveryFolders.map((f) => `${f.label} → ${targetBranchByFolderId[f.id] || tr('newSession.itsDefaultBranch')}`),
                    ].join(' · ')}
                  </span>
                  <Icon name="chevron-down" className={`size-3.5 shrink-0 text-muted-foreground transition-transform ${workOpen ? 'rotate-180' : ''}`} aria-hidden="true" />
                </button>
                {workOpen ? (
                  <div {...part('panel')} className="space-y-2 rounded-md bg-muted/50 p-3 text-xs">
                    <label className="flex items-center justify-between gap-3">
                      <span className="text-muted-foreground"><TermHint term="delivery" /></span>
                      <DeliveryTimingSelect value={shownTiming} testId="new-session-delivery-timing" onChange={setTimingOverride} />
                    </label>
                    {chosenProject.linked_folders.filter((f) => checkedFolderIds.has(f.id)).map((folder) => (
                      <div key={folder.id} className="flex items-center justify-between gap-3">
                        <span className="min-w-0 truncate text-foreground">{folder.label}</span>
                        <div className="flex max-w-[60%] justify-end">
                          <TargetBranchPicker
                            folder={folder}
                            value={targetBranchByFolderId[folder.id] ?? ''}
                            branches={[...(localBranchesByFolderId[folder.id] ?? []), ...(storeFolderBranches[folder.id] ?? [])]}
                            error={branchErrorByFolderId[folder.id]}
                            onRetry={(): void => {
                              setBranchErrorByFolderId(({ [folder.id]: _cleared, ...rest }) => rest);
                              readBranches(folder.id);
                            }}
                            placeholder={tr('newSession.defaultBranch')}
                            align="end"
                            testIdPrefix="new-session-folder-branch"
                            testIdSuffix={`-${folder.id}`}
                            onChange={(b): void => setTargetBranchByFolderId((prev) => ({ ...prev, [folder.id]: b }))}
                          />
                        </div>
                      </div>
                    ))}
                  </div>
                ) : null}
              </section>
            ) : null}

            {!flowLaunch ? (
            <section className="space-y-1">
              <SectionHeading
                title={tr('palette.kind.turn')}
                count={turns.length}
                actions={
                  <Button
                    variant="ghost"
                    size="sm"
                    testId="new-session-add-turn"
                    onClick={addDraftTurn}
                  >
                    <Icon name="plus" />
                    {tr('session.addTurn')}
                  </Button>
                }
              />
              <RemovedModelWarnings agents={agents.filter((a) => turns.some((t) => t.agentNames.includes(a.name)))} />

              <div>
                {turns.map((turn, idx) => (
                  <div
                    key={turn.key}
                    data-testid={`new-session-turn-draft-${String(idx)}`}
                    className="space-y-2 border-t border-border py-3 first:border-t-0 first:pt-1"
                  >
                    <div className="grid grid-cols-12 items-center gap-2">
                      <input
                        {...part('field')}
                        type="text"
                        value={turn.title}
                        aria-label={tr('newSession.turnTitle')}
                        onChange={(e) => {
                          updateDraft(turn.key, { title: e.target.value });
                        }}
                        placeholder={tr('newSession.turnTitle')}
                        className={`${FIELD_CLASS} col-span-4 font-medium`}
                      />
                      <select
                        {...part('field')}
                        value={turn.requirement}
                        aria-label={tr('newSession.outputRequirementFor', { turn: turn.title })}
                        onChange={(e) => {
                          const found = ALL_TURN_OUTPUT_REQUIREMENTS.find(
                            (r) => r === e.target.value,
                          );
                          if (found !== undefined) {
                            updateDraft(turn.key, { requirement: found });
                          }
                        }}
                        className={`${FIELD_CLASS} col-span-3 px-2`}
                      >
                        {ALL_TURN_OUTPUT_REQUIREMENTS.map((req) => (
                          <option key={req} value={req}>
                            {tr('newSession.outputRequirement', { requirement: tr(`newSession.requirement.${req}`) })}
                          </option>
                        ))}
                      </select>
                      {turn.requirement !== 'None' ? (
                        <select
                          {...part('field')}
                          value={turn.expectedKind}
                          aria-label={tr('newSession.outputKindFor', { turn: turn.title })}
                          onChange={(e) => {
                            const found = ALL_OUTPUT_KINDS.find(
                              (k) => k === e.target.value,
                            );
                            if (found !== undefined) {
                              updateDraft(turn.key, { expectedKind: found });
                            }
                          }}
                          className={`${FIELD_CLASS} col-span-2 px-2`}
                        >
                          {ALL_OUTPUT_KINDS.map((kind) => (
                            <option key={kind} value={kind}>
                              {kind}
                            </option>
                          ))}
                        </select>
                      ) : (
                        <span className="col-span-2 text-2xs text-muted-foreground">
                          {tr('newSession.noOutput')}
                        </span>
                      )}
                      <label className="col-span-2 flex items-center gap-1.5 text-2xs text-muted-foreground">
                        <input
                          {...part('checkbox', { state: { checked: turn.humanGate } })}
                          type="checkbox"
                          checked={turn.humanGate}
                          onChange={(e) => {
                            updateDraft(turn.key, {
                              humanGate: e.target.checked,
                            });
                          }}
                          className="size-3 accent-primary"
                        />
                        {/* Only the first row explains the word; the repeats below stay plain. */}
                        {idx === 0 ? <TermHint term="gate">{tr('newSession.humanGate')}</TermHint> : tr('newSession.humanGate')}
                      </label>
                      <div className="col-span-1 flex justify-end">
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          onClick={() => {
                            removeDraftTurn(turn.key);
                          }}
                          ariaLabel={tr('ui.attachment.remove', { name: turn.title })}
                          className="hover:text-status-error"
                        >
                          <Icon name="trash-2" />
                        </Button>
                      </div>
                    </div>

                    <div className="grid grid-cols-12 gap-2">
                      <input
                        {...part('field')}
                        type="text"
                        value={turn.requires}
                        aria-label={tr('turn.meta.requires')}
                        onChange={(e) => {
                          updateDraft(turn.key, { requires: e.target.value });
                        }}
                        placeholder={`${tr('turn.meta.requires')}...`}
                        className={`${FIELD_CLASS} col-span-4`}
                      />
                      <input
                        {...part('field')}
                        type="text"
                        value={turn.outputDescription}
                        aria-label={tr('newSession.outputNote')}
                        onChange={(e) => {
                          updateDraft(turn.key, {
                            outputDescription: e.target.value,
                          });
                        }}
                        placeholder={`${tr('newSession.outputNote')}...`}
                        className={`${FIELD_CLASS} col-span-5`}
                      />
                      <input
                        {...part('field')}
                        type="text"
                        value={turn.loopLabel}
                        aria-label={tr('newSession.loopLabel')}
                        onChange={(e) => {
                          updateDraft(turn.key, { loopLabel: e.target.value });
                        }}
                        placeholder={tr('newSession.loopLabelOptional')}
                        className={`${FIELD_CLASS} col-span-3`}
                      />
                    </div>

                    {agents.length > 0 || turn.agentNames.length > 0 ? (
                      <div
                        role="group"
                        aria-label={tr('newSession.agentsFor', { turn: turn.title })}
                        className="flex flex-wrap items-center gap-1.5"
                      >
                        {turn.agentNames.map((agentName) => (
                          <span
                            key={agentName}
                            className="inline-flex items-center gap-1 rounded-sm bg-primary/14 py-0.5 pr-1 pl-2 text-2xs font-medium text-foreground"
                          >
                            <span>{agentName}</span>
                            <button
                              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                              type="button"
                              aria-label={tr('newSession.removeAgent', { agent: agentName, turn: turn.title })}
                              onClick={() => {
                                toggleTurnAgent(turn.key, agentName);
                              }}
                              className="inline-flex size-3.5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground transition-colors hover:bg-primary/20 hover:text-foreground"
                            >
                              <Icon name="x" className="size-2.5" aria-hidden="true" />
                            </button>
                          </span>
                        ))}
                        {agents.length > 0 ? (
                          <Popover>
                            <PopoverTrigger
                              variant="ghost"
                              ariaLabel={tr('newSession.addAgentTo', { turn: turn.title })}
                              testId={`new-session-turn-add-agent-${String(idx)}`}
                              className="h-6 gap-1 rounded-sm px-2 text-2xs text-muted-foreground hover:bg-accent hover:text-foreground"
                            >
                              <Icon name="plus" className="size-3" aria-hidden="true" />
                              <span>{tr('newSession.addAgent')}</span>
                            </PopoverTrigger>
                            <PopoverContent
                              align="start"
                              className="z-50 max-h-52 w-52 overflow-y-auto p-1"
                            >
                              {agents.map((agent) => {
                                const selected = turn.agentNames.includes(
                                  agent.name,
                                );
                                return (
                                  <button
                                    {...part('menu-item', { state: { checked: selected } })}
                                    key={agent.id}
                                    type="button"
                                    aria-pressed={selected}
                                    onClick={() => {
                                      toggleTurnAgent(turn.key, agent.name);
                                    }}
                                    className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1 text-left text-xs text-popover-foreground transition-colors hover:bg-accent"
                                  >
                                    <span className="truncate">{agent.name}</span>
                                    {selected ? (
                                      <Icon name="check"
                                        className="size-3.5 shrink-0 text-primary"
                                        aria-hidden="true"
                                      />
                                    ) : null}
                                  </button>
                                );
                              })}
                            </PopoverContent>
                          </Popover>
                        ) : null}
                      </div>
                    ) : null}
                  </div>
                ))}
              </div>
            </section>
            ) : null}
            {launchError !== null ? (
              <Alert variant="destructive" testId="new-session-launch-error">
                <AlertDescription>
                  {launchError}
                  {launchIdentityBlockers.length > 0 ? <IdentityBlockerList blockers={launchIdentityBlockers} testId="new-session-launch-identity" /> : null}
                </AlertDescription>
              </Alert>
            ) : null}
          </div>

          {needsDisclaimer ? <ExecutionDisclaimerPanel className="border-t border-border px-5 py-4" /> : null}

          <div className="flex items-center justify-between gap-2 border-t border-border px-5 py-3">
            <div className="flex items-center gap-3">
              <YoloSwitchesPopover
                testId="new-session-yolo"
                openUp
                value={yoloSwitches}
                flowDefaults={yoloFlowDefaults}
                onToggle={(kind, on) => {
                  const next = withYoloSwitch(yoloSwitches, kind, on);
                  userToggledYoloRef.current = true;
                  setChoices((c) => ({ ...c, yolo: next }));
                  setYoloEnabled(isYoloOn(next));
                }}
              />
              {chosenProject?.settings?.commit_author_mode != null ? (
                <span
                  data-testid="new-session-project-defaults"
                  className="text-2xs text-muted-foreground"
                >
                  {tr('newSession.author', { mode: tr(chosenProject.settings.commit_author_mode === 'KeepAgentName' ? 'session.commitAuthor.keepAgentName' : 'session.commitAuthor.useGitConfig') })}
                </span>
              ) : null}
              <EnvironmentStartLine projectId={chosenProject?.id ?? null} harnessIds={sessionHarnessIds(agents, flowLaunch ? agentNodes : [], flowLaunch ? [] : turns.flatMap((t) => t.agentNames))} />
              <PlanPreviewLine harnessIds={sessionHarnessIds(agents, flowLaunch ? agentNodes : [], flowLaunch ? [] : turns.flatMap((t) => t.agentNames))} />
              {!hasChosenProject ? (
                <p
                  data-testid="new-session-project-hint"
                  className="text-2xs text-muted-foreground"
                >
                  {tr('newSession.selectProject')}
                </p>
              ) : null}
            </div>
            <div className="flex items-center gap-2">
              <Button
                variant="ghost"
                onClick={onClose}
                disabled={submitting}
              >
                {tr('ui.common.cancel')}
              </Button>
              <Button
                type="submit"
                variant="primary"
                testId="new-session-submit"
                disabled={cannotStart}
              >
                {tr('newSession.start')}
              </Button>
            </div>
          </div>
        </form>
      </div>
      <DisableImpactConfirmModal
        open={impactOpen}
        mode="start_run"
        targetLabel={selectedFlow?.name}
        effects={impactEffects}
        loading={submitting}
        onConfirm={() => {
          setImpactOpen(false);
          if (chosenProject !== undefined) void launch(buildRequest(chosenProject));
        }}
        onCancel={() => setImpactOpen(false)}
      />
    </div>
  );
}

/** Four `text-xs` lines (1rem each) with their 0.125rem gaps. */
const ESTIMATE_BLOCK_CLASS = 'min-h-17.5 space-y-0.5';

/**
 * The plans of the session's CLIs before it starts: each CLI's tightest window as it printed it,
 * or "not reported" for one that printed windows without a share now. A CLI that never printed a
 * window is left out; nothing before the windows are read.
 */
function PlanPreviewLine(props: { readonly harnessIds: readonly string[] }): ReactElement | null {
  const windows = useContext(PlanWindowsContext)?.windows ?? [];
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const parts = props.harnessIds.flatMap((id) => {
    if (!windows.some((w) => w.harness_id === id)) return [];
    const name = harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
    const w = tightestWindow(windows, id);
    const share = w === null ? null : windowShare(w);
    return [w === null || share === null ? `${name} ${WINDOW_NOT_REPORTED}` : `${name} ${w.sample.label} ${String(Math.round(share))}% used`];
  });
  if (parts.length === 0) return null;
  return (
    <span data-testid="new-session-plan-preview" className="text-2xs tabular-nums text-muted-foreground">
      {`Plans: ${parts.join(' · ')}`}
    </span>
  );
}

type PreRunRead = PreRunEstimateResponse | 'loading' | 'failed';

/**
 * The pre-run estimate of `flowId` for `projectId`, read once per pair; null when there is
 * nothing to read (no client, no flow or no project).
 */
function usePreRunEstimate(client: EstimateApiClient | undefined, flowId: string | null, projectId: string | null): PreRunRead | null {
  const key = client !== undefined && flowId !== null && projectId !== null ? `${flowId}:${projectId}` : null;
  const [loaded, setLoaded] = useState<{ readonly key: string; readonly read: PreRunEstimateResponse | 'failed' } | null>(null);
  useEffect(() => {
    if (key === null || client === undefined || flowId === null || projectId === null) return undefined;
    let live = true;
    void client.preRun(flowId, projectId).then((res) => { if (live) setLoaded({ key, read: res }); }, () => { if (live) setLoaded({ key, read: 'failed' }); });
    return () => { live = false; };
  }, [key, client, flowId, projectId]);
  if (key === null) return null;
  return loaded?.key === key ? loaded.read : 'loading';
}

/**
 * The size a session is held to: Auto first and chosen by default, then Small, Medium and Large
 * with the minutes of the flow's own policy from the pre-run read. Their width is held while the
 * read is out, so nothing moves when the minutes arrive.
 */
function AppetiteChoiceField(props: { readonly value: AppetiteChoice; readonly onChange: (next: AppetiteChoice) => void; readonly preRun: PreRunRead | null }): ReactElement {
  const { value, onChange, preRun } = props;
  const policy = typeof preRun === 'object' && preRun !== null ? preRun.appetite_policy ?? null : null;
  const { t: tr } = useI18n();
  return (
    <div>
      <span className={`block ${LABEL_CLASS}`}>{tr('newSession.appetite')}</span>
      <ToggleGroup
        value={value}
        onValueChange={(next) => { onChange(next === 'small' || next === 'medium' || next === 'large' ? next : 'auto'); }}
        ariaLabel={tr('newSession.appetite')}
        testId="new-session-appetite"
        className="mt-1 flex w-fit"
      >
        <ToggleGroupItem value="auto" testId="new-session-appetite-auto">{tr('newSession.appetiteAuto')}</ToggleGroupItem>
        {APPETITE_SIZES.map((size) => (
          <ToggleGroupItem key={size} value={size} testId={`new-session-appetite-${size}`}>
            {appetiteLabel(size)}
            <span className="ml-1.5 inline-block min-w-12 text-left tabular-nums text-muted-foreground">
              {policy !== null ? formatAppetiteMinutes(appetiteMinutes(policy, size)) : ''}
            </span>
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
    </div>
  );
}

/**
 * The S, M and L ranges of the chosen flow before a session starts, and that its cards are known
 * after Planning. Their lines' height is held while the read is out, so the dialog does not
 * shift; a failed read, and a flow with no sizes (it never has cards), show nothing.
 */
function PreRunEstimate(props: { readonly answer: PreRunRead }): ReactElement | null {
  const { answer } = props;
  const { t: tr } = useI18n();
  if (answer === 'failed') return null;
  if (answer === 'loading') return <div data-testid="new-session-estimate-loading" aria-busy="true" className={ESTIMATE_BLOCK_CLASS} />;
  if (answer.sizes.length === 0) return null;
  return (
    <div data-testid="new-session-estimate" className={ESTIMATE_BLOCK_CLASS}>
      {answer.sizes.map((e) => (
        <p key={e.size} className="text-xs">
          <span className="mr-2 font-medium text-muted-foreground">{e.size}</span>
          <EstimateRanges estimate={e} />
        </p>
      ))}
      <p className="text-xs text-muted-foreground">{tr('newSession.cardsAfterPlanning')}</p>
    </div>
  );
}

export function NewSessionModal(
  props: NewSessionModalProps,
): ReactElement | null {
  const { isOpen, ...rest } = props;
  if (!isOpen) {
    return null;
  }
  const instanceKey = `${rest.defaultProjectId ?? 'default'}:${rest.defaultSpecId ?? ''}`;
  return <NewSessionModalBody key={instanceKey} {...rest} />;
}
