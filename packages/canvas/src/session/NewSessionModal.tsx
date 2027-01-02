import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import {
  activePluginSwitches,
  repeatProblems,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  AppetiteChoice,
  CommitAuthorMode,
  CreateSessionRequest,
  CreateSessionTurnInput,
  DeliveryPolicy,
  DisabledNodeEffect,
  FieldValidationError,
  FlowId,
  FlowNode,
  FlowTemplateListEntry,
  NewTargetBranch,
  Project,
  ProjectId,
  ProjectSpecSummary,
  Session,
  SessionAttachment,
  SessionFolderBinding,
  SessionPreflightResponse,
  SessionTemplateDocument,
  SpecId,
  YoloConfig,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  blockersFromPreflight,
  flowOutputsCode,
  gitIdentityBlockers,
  isDisclaimerRequired,
  isFlowNodeDisabled,
  isYoloOn,
  useAppSettingsStore,
  useDisclaimerStore,
  usePluginsStore,
  useProjectStore,
  useSessionStore,
  withYoloSwitch,
} from '@prometheon/domain';
import type {
  EstimateApiClient,
  GitDeliveryApiClient,
  GitIdentityBlocker,
  Spec002ApiClient,
  Spec003ApiClient,
} from '@prometheon/domain';
import {
  Alert,
  AlertDescription,
  Button,
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  FIELD_CLASS,
  Icon,
  TermHint,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import { DisableImpactConfirmModal } from '../flows/DisableImpactConfirmModal';
import { pluginDisplayName, pluginIsListedOff, sessionTemplatePluginName } from '../flows/paletteHelpers';
import { IdentityBlockerList, useProjectIdentity } from '../home/CommitIdentityChip';
import {
  getCachedOfflineBundledSessionTemplates,
  loadOfflineBundledAgents,
  loadOfflineBundledSessionTemplates,
  useOfflineBundledAgents,
  useOfflineBundledFlows,
} from '../offlineDefinitions';
import { ExecutionDisclaimerPanel } from '../trust/ExecutionDisclaimerPanel';
import { EnvironmentStartLine, sessionHarnessIds } from '../workspace/ProjectEnvironmentPanel';
import { branchReadError, folderHasGit } from '../workspace/TargetBranchPicker';
import { branchProblemText, composedBranchName, newBranchProblem } from '../workspace/newBranchName';
import type { NewBranchDraft } from '../workspace/newBranchName';
import { YoloSwitchesPopover } from './YoloSwitchesPopover';
import { extractInputFields, formatLaunchSummary, isRepeatField, launchRepeat } from './launchFormHelpers';
import { AppetiteChoiceField, PlanPreviewLine, PreRunEstimate, usePreRunEstimate } from './newSession/NewSessionEstimateWidgets';
import { NewSessionFlowLaunchSection } from './newSession/NewSessionFlowLaunchSection';
import { NewSessionFoldersSection } from './newSession/NewSessionFoldersSection';
import type { DeliveryTimingSource } from './newSession/NewSessionFoldersSection';
import { NewSessionTemplateSection } from './newSession/NewSessionTemplateSection';
import { NewSessionTurnsSection } from './newSession/NewSessionTurnsSection';
import {
  CUSTOM_PRESET_ID,
  EMPTY_CHOICES,
  GIVEN_RECHECK_DELAY_MS,
  IMPACT_BY_STATUS,
  LABEL_CLASS,
  attachmentLimitError,
  buildCustomBlankTurnDraft,
  defaultBranchMap,
  defaultCheckedFolderIds,
  deriveSessionTitle,
  enrichTemplateDocument,
  isUsableTargetBranch,
  isWritableGitFolder,
  mapTemplateConfigToTurnDrafts,
  readAttachment,
  seedYoloEnabled,
} from './newSession/newSessionHelpers';
import type { CheckOutcome, EditableTurnDraft } from './newSession/newSessionHelpers';
import { clearNewSessionDraft, peekNewSessionDraft } from './newSession/newSessionDraft';
import { readNewSessionMemory, rememberMoreOptionsOpen, rememberSessionStart, rememberedFlowFor } from './newSession/newSessionMemory';

export {
  GIVEN_RECHECK_DELAY_MS,
  attachmentKind,
  readAttachment,
} from './newSession/newSessionHelpers';

/** The field a refused new branch names: `folder_new_branches.<folder id>`. */
const NEW_BRANCH_FIELD = 'folder_new_branches.';
/** Refusals only the daemon can find (a remote's branches, two folders of one repository). */
const DAEMON_ONLY_NEW_BRANCH_CODES: ReadonlySet<string> = new Set(['branch_on_remote', 'branch_asked_twice']);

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

  const offlineFlows = useOfflineBundledFlows(spec003Client, flows === undefined);
  const offlineAgents = useOfflineBundledAgents(spec003Client);
  const resolvedFlows = useMemo<readonly FlowTemplateListEntry[]>(
    () => flows ?? offlineFlows,
    [flows, offlineFlows],
  );

  const [rawTemplates, setRawTemplates] = useState<readonly SessionTemplateDocument[]>(
    () => getCachedOfflineBundledSessionTemplates(spec003Client),
  );
  const [templatesLoadError, setTemplatesLoadError] = useState<string | null>(null);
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

  // What this browser remembers: More options, the last project and each project's last flow.
  const [memory] = useState(readNewSessionMemory);
  // The project: the one given, else the last used, else the only one there is.
  const initialMatchedProject = ((): Project | undefined => {
    const usable = projects.filter((p) => p.available !== false);
    if (defaultProjectId !== undefined && defaultProjectId !== null) return usable.find((p) => p.id === defaultProjectId);
    return usable.find((p) => p.id === memory.lastProjectId) ?? (usable.length === 1 ? usable[0] : undefined);
  })();

  const [projectId, setProjectId] = useState<string>(
    initialMatchedProject !== undefined ? initialMatchedProject.id : '',
  );
  // The flow last used in that project, while it still exists; the person can pick another.
  const [rememberedFlowId] = useState<FlowId | null>(() =>
    rememberedFlowFor(memory, initialMatchedProject?.id ?? '', new Set(resolvedFlows.map((f) => f.id))),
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
  // A brief typed on Home arrives with the form; it is cleared once the form shows it.
  const [arrivedBrief] = useState<string | null>(peekNewSessionDraft);
  useEffect((): void => { clearNewSessionDraft(); }, []);
  const [brief, setBrief] = useState<string>(arrivedBrief ?? '');
  const [briefSourceMode, setBriefSourceMode] = useState<'brief' | 'spec'>(defaultSpecId != null ? 'spec' : 'brief');
  const [selectedSpecId, setSelectedSpecId] = useState<string>(defaultSpecId ?? '');
  const [selectedSpecVersion, setSelectedSpecVersion] = useState<number | null>(defaultSpecVersion ?? initialMatchedSpec?.current_version ?? null);
  const [skipSpecTurn, setSkipSpecTurn] = useState<boolean>(defaultSpecId != null);
  const [loadedSpecsByProject, setLoadedSpecsByProject] = useState<Readonly<Record<string, readonly ProjectSpecSummary[]>>>({});
  const [selectedTemplateId, setSelectedTemplateId] = useState<string>(
    firstTemplate !== undefined ? firstTemplate.template_id : CUSTOM_PRESET_ID,
  );
  const [selectedFlowId, setSelectedFlowId] = useState<FlowId | null>(
    rememberedFlowId ?? (firstTemplate !== undefined ? (firstTemplate.config.flow_id ?? null) : null),
  );
  const [yoloEnabled, setYoloEnabled] = useState<boolean>(
    () => seedYoloEnabled(initialMatchedProject?.settings?.yolo_defaults, firstTemplate?.config.yolo_default ?? false),
  );
  const [turns, setTurns] = useState<readonly EditableTurnDraft[]>(() =>
    firstTemplate !== undefined
      ? mapTemplateConfigToTurnDrafts(firstTemplate.config, agents, offlineAgents)
      : [buildCustomBlankTurnDraft()],
  );
  const [submitting, setSubmitting] = useState<boolean>(false);
  const { t: tr, locale } = useI18n();
  const storeFolderBranches = useProjectStore((s) => s.folderBranchesById);
  const [checkedFolderIds, setCheckedFolderIds] = useState<ReadonlySet<string>>(() => defaultCheckedFolderIds(initialMatchedProject));
  const [targetBranchByFolderId, setTargetBranchByFolderId] = useState<Readonly<Record<string, string>>>(() => defaultBranchMap(initialMatchedProject));
  const [userEditedBranchIds, setUserEditedBranchIds] = useState<ReadonlySet<string>>(() => new Set());
  const userEditedBranchIdsRef = useRef<Set<string>>(new Set());
  const [localBranchesByFolderId, setLocalBranchesByFolderId] = useState<Readonly<Record<string, readonly string[]>>>({});
  // Branches to make when the session starts, by folder id (made by the daemon at the start).
  const [newBranchByFolderId, setNewBranchByFolderId] = useState<Readonly<Record<string, NewBranchDraft>>>({});
  // The daemon's refusals of new branches at the last start, with the drafts they answered: shown
  // until a draft changes.
  const [newBranchRefusals, setNewBranchRefusals] = useState<{ readonly drafts: string; readonly byFolderId: Readonly<Record<string, string>> } | null>(null);
  // "Where the work goes": the launch's own timing (none keeps the project's).
  const [timingOverride, setTimingOverride] = useState<DeliveryPolicy | null>(null);
  // Auto (the team sizes it) is sent as nothing.
  const [appetite, setAppetite] = useState<AppetiteChoice>('auto');
  const [branchErrorByFolderId, setBranchErrorByFolderId] = useState<Readonly<Record<string, string>>>({});
  const seededProjectIdRef = useRef<string>(initialMatchedProject?.id ?? '');
  const seededFolderCountRef = useRef<number>(initialMatchedProject?.linked_folders.length ?? 0);
  const [flowLaunch, setFlowLaunch] = useState<boolean>(rememberedFlowId !== null);
  // Set with `flowLaunch`, so templates that load late leave a chosen flow alone.
  const flowLaunchRef = useRef<boolean>(rememberedFlowId !== null);
  const userPickedFlowRef = useRef<boolean>(false);
  // Whether the flow shown was chosen by memory rather than by the person.
  const autoFlowRef = useRef<boolean>(rememberedFlowId !== null);
  // More options: the remembered state; a refusal inside opens it until it is closed for that refusal.
  const [moreOpen, setMoreOpen] = useState<boolean>(memory.moreOptionsOpen);
  const [closedOnRefusal, setClosedOnRefusal] = useState<string>('');
  const moreId = useId();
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
    const applyLoadedTemplates = (
      fetched: readonly SessionTemplateDocument[],
      fallbackAgents: readonly AgentProfile[],
    ): void => {
      setTemplatesLoadError(null);
      setRawTemplates(fetched);
      if (!userPickedTemplateRef.current) {
        const { agents: latestAgents, projects: latestProjects, projectId: latestProjectId } = templateContextRef.current;
        const activeProject = latestProjects.find((p) => p.id === latestProjectId && p.available !== false);
        const projectYolo = activeProject?.settings?.yolo_defaults;
        const first = fetched[0];
        if (first !== undefined) {
          setSelectedTemplateId(first.template_id);
          if (!flowLaunchRef.current) setSelectedFlowId(first.config.flow_id ?? null);
          if (!userToggledYoloRef.current) setYoloEnabled(seedYoloEnabled(projectYolo, first.config.yolo_default));
          setTurns(mapTemplateConfigToTurnDrafts(first.config, latestAgents, fallbackAgents));
        } else {
          setSelectedTemplateId(CUSTOM_PRESET_ID);
          if (!flowLaunchRef.current) setSelectedFlowId(null);
          if (!userToggledYoloRef.current) setYoloEnabled(seedYoloEnabled(projectYolo, false));
          setTurns([buildCustomBlankTurnDraft()]);
        }
      }
    };

    if (spec003Client === undefined) {
      let cancelled = false;
      void Promise.all([
        loadOfflineBundledSessionTemplates(spec003Client),
        loadOfflineBundledAgents(spec003Client),
      ])
        .then(([offlineDocs, loadedOfflineAgents]) => {
          if (!cancelled) {
            applyLoadedTemplates(offlineDocs, loadedOfflineAgents);
          }
        })
        .catch((): void => {
          // Offline bundle chunk failed to load; leave fallback empty.
        });
      return () => { cancelled = true; };
    }
    if (typeof spec003Client.listSessionTemplates !== 'function') {
      return undefined;
    }
    let cancelled = false;
    void spec003Client
      .listSessionTemplates()
      .then((fetched) => {
        if (cancelled || !Array.isArray(fetched)) return;
        applyLoadedTemplates(fetched, []);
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
    return () => { cancelled = true; };
  }, [spec003Client]);

  const chosenProject = projects.find((p) => p.id === projectId && p.available !== false);
  const hasChosenProject = chosenProject !== undefined;
  const folderIdentity = useProjectIdentity(identityClient, chosenProject?.id ?? null);

  const handleSelectTemplate = (doc: SessionTemplateDocument): void => {
    userPickedTemplateRef.current = true;
    setSelectedTemplateId(doc.template_id);
    setSelectedFlowId(doc.config.flow_id ?? null);
    if (!userToggledYoloRef.current) setYoloEnabled(seedYoloEnabled(chosenProject?.settings?.yolo_defaults, doc.config.yolo_default));
    setTurns(mapTemplateConfigToTurnDrafts(doc.config, agents, offlineAgents));
  };

  const handleSelectCustom = (): void => {
    userPickedTemplateRef.current = true;
    setSelectedTemplateId(CUSTOM_PRESET_ID);
    setSelectedFlowId(null);
    if (!userToggledYoloRef.current) setYoloEnabled(seedYoloEnabled(chosenProject?.settings?.yolo_defaults, false));
    setTurns([buildCustomBlankTurnDraft()]);
  };

  const handleTemplateImported = (rawDoc: SessionTemplateDocument, enrichedDoc: SessionTemplateDocument): void => {
    setRawTemplates((prev) => [...prev.filter((item) => item.template_id !== rawDoc.template_id), rawDoc]);
    handleSelectTemplate(enrichedDoc);
  };

  const updateDraft = (key: string, patch: Partial<EditableTurnDraft>): void => {
    setTurns((prev) => prev.map((item) => (item.key === key ? { ...item, ...patch } : item)));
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
        if (item.key !== turnKey) return item;
        const exists = item.agentNames.includes(agentName);
        return {
          ...item,
          agentNames: exists ? item.agentNames.filter((n) => n !== agentName) : [...item.agentNames, agentName],
        };
      }),
    );
  };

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
        setTargetBranchByFolderId((prev) => {
          if (userEditedBranchIdsRef.current.has(folderId)) return prev;
          const current = (prev[folderId] ?? '').trim();
          if (current.length > 0 && !isUsableTargetBranch(current, b)) {
            return { ...prev, [folderId]: '' };
          }
          return prev;
        });
      })
      .catch((err: unknown) => { if (!isCancelled()) setBranchErrorByFolderId((p) => ({ ...p, [folderId]: branchReadError(err) })); });
  }, [chosenProject, listFolderBranches, identityClient]);

  useEffect(() => {
    if (chosenProject === undefined) return;
    if (
      seededProjectIdRef.current === chosenProject.id &&
      seededFolderCountRef.current === 0 &&
      chosenProject.linked_folders.length > 0
    ) {
      seededFolderCountRef.current = chosenProject.linked_folders.length;
      userEditedBranchIdsRef.current = new Set();
      setCheckedFolderIds(defaultCheckedFolderIds(chosenProject));
      setTargetBranchByFolderId(defaultBranchMap(chosenProject));
      setUserEditedBranchIds(new Set());
      setNewBranchByFolderId({});
    }
  }, [chosenProject]);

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

  // The folders' branches as the picker lists them, and the new branches this start makes.
  const branchesOf = (folderId: string): readonly string[] =>
    [...(localBranchesByFolderId[folderId] ?? []), ...(storeFolderBranches[folderId] ?? [])].filter((b) => isUsableTargetBranch(b));
  const refusalByFolderId: Readonly<Record<string, string>> =
    newBranchRefusals !== null && newBranchRefusals.drafts === JSON.stringify(newBranchByFolderId) ? newBranchRefusals.byFolderId : {};
  const newBranches = (chosenProject?.linked_folders ?? [])
    .filter((f) => selectedFlowProducesCode && checkedFolderIds.has(f.id) && folderHasGit(f) && f.access === 'ReadWrite')
    .flatMap((f) => {
      const draft = newBranchByFolderId[f.id];
      return draft !== undefined ? [{ folder: f, draft, problem: newBranchProblem(draft, branchesOf(f.id)), refusal: refusalByFolderId[f.id] }] : [];
    });
  const newBranchBlock = newBranches.find((b) => b.problem !== null || b.refusal !== undefined);

  const selectedTemplateDoc = templates.find((doc) => doc.template_id === selectedTemplateId) ?? null;
  const selectedFlow = selectedFlowId !== null ? resolvedFlows.find((f) => f.id === selectedFlowId) : undefined;
  const estimateFlowId = flowLaunch ? selectedFlowId : selectedTemplateDoc?.config.flow_id;
  const templateFromPlugin = selectedTemplateDoc !== null ? sessionTemplatePluginName(selectedTemplateDoc, installedPlugins) : null;
  const flowFromPlugin = flowLaunch && selectedFlow?.source_plugin_id != null ? pluginDisplayName(selectedFlow.source_plugin_id, installedPlugins) : null;
  const flowSteps = selectedFlow?.ui_meta?.turns ?? [];
  // The title the session gets when none is typed: the brief's first line, else the spec's, the flow's or the template's name.
  const autoTitle = deriveSessionTitle({
    typed: '',
    brief: briefSourceMode === 'brief' ? brief : '',
    specTitle: briefSourceMode === 'spec' ? selectedSpec?.title : undefined,
    flowOrTemplateName: flowLaunch ? selectedFlow?.name : selectedTemplateDoc?.config.name ?? (selectedTemplateId === CUSTOM_PRESET_ID ? tr('newSession.custom') : undefined),
    fallback: tr('newSession.title'),
  });
  const sessionTitle = title.trim().length > 0 ? title.trim() : autoTitle;

  const knownFlowIds = useMemo<ReadonlySet<string>>(() => new Set(resolvedFlows.map((f) => f.id)), [resolvedFlows]);
  // The person's own flows first, then the templates, as on the Flows page.
  const flowGroups = useMemo(() => {
    const created = resolvedFlows.filter((f) => f.ui_meta?.is_template !== true);
    const shipped = resolvedFlows.filter((f) => f.ui_meta?.is_template === true);
    return [
      { key: 'flows.created' as const, flows: created },
      { key: 'flows.templates' as const, flows: shipped },
    ].filter((group) => group.flows.length > 0);
  }, [resolvedFlows]);
  const sizesTheFlow = flowSteps.some((s) => s.output_kind === 'Cards' || s.step_mode === 'per_card_loop');
  const preRun = usePreRunEstimate(estimateClient, sizesTheFlow ? estimateFlowId ?? null : null, chosenProject?.id ?? null);
  const agentNodes = (selectedFlow?.nodes ?? []).filter((n) => 'Agent' in n.kind);
  const projectOffIds = new Set<string>(chosenProject?.settings?.disabled_node_ids ?? []);
  const reportOffIds = new Set<string>((preflight?.report.checks ?? []).filter((c) => c.id.startsWith('node_turned_off')).flatMap((c) => (c.node_id != null ? [c.node_id] : [])));
  const isTurnedOff = (node: FlowNode): boolean => {
    const override = choices.node_overrides?.find((o) => o.node_id === node.id)?.changes.enabled;
    if (override === true) return false;
    return override === false || choices.disabled_node_ids?.includes(node.id) === true || projectOffIds.has(node.id) || reportOffIds.has(node.id);
  };
  const isNodeOff = (node: FlowNode): boolean =>
    isTurnedOff(node) || (isFlowNodeDisabled(node) && choices.node_overrides?.find((o) => o.node_id === node.id)?.changes.enabled !== true);
  const offNodes = flowLaunch ? agentNodes.filter(isTurnedOff) : [];

  const knownYolo = choices.yolo ?? chosenProject?.settings?.yolo ?? selectedFlow?.ui_meta?.default_yolo ??
    (userYolo !== null && isYoloOn(userYolo) ? userYolo : null);
  const yoloSwitches: YoloConfig = yoloEnabled ? knownYolo ?? {} : {};
  const yoloFlowDefaults = yoloEnabled && knownYolo === null;

  // Delivery timing: the person's choice here, else the project's own setting, else the timing of
  // the template that matches the launch (in flow mode the flow's, never a hidden pick), else the
  // app default.
  const launchTemplate = flowLaunch ? templates.find((t) => t.config.flow_id === selectedFlowId) ?? null : selectedTemplateDoc;
  const projectTiming = chosenProject?.settings?.delivery_policy ?? null;
  const templateTiming = launchTemplate?.config.delivery_policy ?? null;
  const shownTiming: DeliveryPolicy = timingOverride ?? projectTiming ?? templateTiming ?? 'AfterEachCard';
  const timingSource: DeliveryTimingSource = timingOverride !== null ? null
    : projectTiming !== null ? 'project' : templateTiming !== null ? 'template' : null;

  const buildRequest = (project: Project): CreateSessionRequest => {
    const trimmedTitle = sessionTitle;
    const turnInputs: CreateSessionTurnInput[] = flowLaunch ? [] : turns
      .filter((t) => t.title.trim().length > 0)
      .map((t) => ({
        title: t.title.trim(),
        round: t.round,
        requires: t.requires.trim() || 'Workspace ready',
        output_spec: {
          requirement: t.requirement,
          expected_kind: t.requirement === 'None' ? null : t.expectedKind,
          description: t.requirement === 'None' ? t.outputDescription.trim() || 'No output expected' : t.outputDescription.trim(),
        },
        human_gate: t.humanGate,
        loop_label: t.loopLabel.trim().length > 0 ? t.loopLabel.trim() : null,
        agent_names: [...t.agentNames],
      }));

    const resolvedDeliveryPolicy: DeliveryPolicy | null =
      timingOverride ?? project.settings?.delivery_policy ?? templateTiming ?? null;
    const resolvedCommitAuthorMode: CommitAuthorMode | null =
      project.settings?.commit_author_mode ?? selectedTemplateDoc?.config.commit_author_mode ?? null;

    const defaults = defaultBranchMap(project, localBranchesByFolderId);
    const folderBindings: SessionFolderBinding[] = project.linked_folders
      .filter((f) => checkedFolderIds.has(f.id))
      .map((f) => {
        if (newBranches.some((b) => b.folder.id === f.id)) return { folder_id: f.id, target_branch: null, session_branch: null };
        const rawSelected = (targetBranchByFolderId[f.id] ?? '').trim();
        const loadedBranches = localBranchesByFolderId[f.id];
        const branch = !folderHasGit(f)
          ? ''
          : userEditedBranchIds.has(f.id)
            ? rawSelected
            : isUsableTargetBranch(rawSelected, loadedBranches)
              ? rawSelected
              : '';
        return { folder_id: f.id, target_branch: branch.length > 0 ? branch : null, session_branch: null };
      });
    const chosenTargets: Record<string, string> = {};
    for (const binding of folderBindings) {
      const branch = binding.target_branch ?? '';
      if (branch.length > 0 && branch !== (defaults[binding.folder_id] ?? '').trim()) {
        chosenTargets[binding.folder_id] = branch;
      }
    }
    const madeBranches: Record<string, NewTargetBranch> = Object.fromEntries(
      newBranches.map((b) => [b.folder.id, { name: composedBranchName(b.draft.name), start_from: b.draft.startFrom }]),
    );
    const { title: _title, brief: _brief, yolo_enabled: _yolo, turns: _turns, ...launchChoices } = choices;

    return {
      ...(flowLaunch ? { ...launchChoices, selected_folder_ids: [...checkedFolderIds] } : {}),
      ...(flowLaunch && attachments.length > 0 ? { attachments: [...attachments] } : {}),
      project_id: project.id,
      flow_id: selectedFlowId,
      project_name: project.name,
      title: trimmedTitle,
      brief: briefSourceMode === 'spec' && selectedSpec !== undefined ? brief.trim() || selectedSpec.title || trimmedTitle : brief.trim().length > 0 ? brief : trimmedTitle,
      yolo_enabled: yoloFlowDefaults || isYoloOn(yoloSwitches),
      ...(isYoloOn(yoloSwitches) ? { yolo: yoloSwitches } : {}),
      turns: turnInputs,
      ...(briefSourceMode === 'spec' && selectedSpec !== undefined ? { spec_id: selectedSpec.id, spec_version: selectedSpecVersion ?? selectedSpec.current_version, skip_spec_turn: skipSpecTurn } : {}),
      ...(project.linked_folders.length > 0 || folderBindings.length > 0 ? { folder_bindings: folderBindings } : {}),
      ...(Object.keys(chosenTargets).length > 0 ? { folder_target_branches: chosenTargets } : {}),
      ...(Object.keys(madeBranches).length > 0 ? { folder_new_branches: madeBranches } : {}),
      ...(resolvedDeliveryPolicy !== null ? { delivery_policy: resolvedDeliveryPolicy } : {}),
      ...(resolvedCommitAuthorMode !== null ? { commit_author_mode: resolvedCommitAuthorMode } : {}),
      ...(sizesTheFlow && appetite !== 'auto' ? { appetite } : {}),
    };
  };

  const launchReq = flowLaunch && chosenProject !== undefined && selectedFlowId !== null ? buildRequest(chosenProject) : null;
  const preflightKey = launchReq === null ? '' : JSON.stringify({ ...launchReq, title: '', brief: '', named_inputs: null, attachments: null, folder_new_branches: null });

  const givenTypedRef = useRef<boolean>(false);
  const launchReqRef = useRef<CreateSessionRequest | null>(null);
  useEffect(() => {
    launchReqRef.current = launchReq;
  }, [launchReq, launchReqRef]);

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

  useEffect(() => {
    const typed = givenTypedRef.current;
    givenTypedRef.current = false;
    const current = launchReqRef.current;
    if (preflightKey.length === 0 || current === null) return undefined;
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
      const d = res.defaults;
      setChoices((c) => ({
        ...c,
        input_is_spec: d.input_is_spec ?? null,
        cards_by: d.cards_by ?? null,
        max_rounds: d.max_rounds ?? null,
        named_inputs: d.named_inputs ?? null,
        node_overrides: d.node_overrides ?? null,
        disabled_node_ids: d.disabled_node_ids ?? null,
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
  const repeatRefused = launchReq !== null && !flowSteps.some((s) => s.step_mode === 'per_card_loop') &&
    repeatProblems(launchRepeat(launchReq, selectedFlow?.ui_meta?.repeat ?? null), false).length > 0;
  const cannotStart = submitting || needsDisclaimer || !hasChosenProject || folderScopeError !== null || (briefSourceMode === 'spec' && selectedSpec === undefined) || (launchReq !== null && preflight?.report.can_launch === false) || (launchReq !== null && missingIdentity.length > 0) || repeatRefused || (launchReq !== null && preflightRefusal !== null) || newBranchBlock !== undefined;
  // Why Start is off, in the order the checks above run: shown as its title.
  const startOffReason = ((): string | undefined => {
    if (submitting) return undefined;
    if (needsDisclaimer) return tr('newSession.startOff.disclaimer');
    if (!hasChosenProject) return tr('newSession.selectProject');
    if (folderScopeError !== null) return folderScopeError;
    if (briefSourceMode === 'spec' && selectedSpec === undefined) return tr('newSession.chooseSpec');
    if (launchReq !== null && preflight?.report.can_launch === false) {
      return preflight.report.checks.find((c) => c.status === 'Fail')?.summary ?? tr('newSession.cannotStart');
    }
    if (launchReq !== null && missingIdentity.length > 0) return tr('newSession.gitIdentity');
    if (repeatRefused) return tr('newSession.moreOptionsNeedChange');
    if (launchReq !== null && preflightRefusal !== null) return preflightRefusal;
    if (newBranchBlock !== undefined) {
      const problem = newBranchBlock.problem !== null ? branchProblemText(newBranchBlock.problem) : (newBranchBlock.refusal ?? '');
      return tr('newSession.startOff.newBranch', { folder: newBranchBlock.folder.label, problem });
    }
    return undefined;
  })();

  // A refusal that sits inside More options opens it until it is closed for that refusal, so nothing that stops the start is hidden.
  const refusalInside = [
    folderScopeError,
    launchReq !== null && preflight?.report.can_launch === false ? `checks:${preflight.report.checks.filter((c) => c.status === 'Fail').map((c) => c.id).join(',')}` : null,
    launchReq !== null && missingIdentity.length > 0 ? 'identity' : null,
    launchReq !== null ? preflightRefusal : null,
    repeatRefused || launchFields.some((f) => isRepeatField(f.field)) ? 'repeat' : null,
  ].filter((r): r is string => r !== null && r.length > 0).join('|');
  const moreShown = moreOpen || (refusalInside.length > 0 && refusalInside !== closedOnRefusal);
  const toggleMore = (): void => {
    const next = !moreShown;
    setMoreOpen(next);
    rememberMoreOptionsOpen(next);
    if (!next) setClosedOnRefusal(refusalInside);
  };

  const launch = async (req: CreateSessionRequest): Promise<void> => {
    setSubmitting(true);
    setLaunchError(null);
    setLaunchIdentityBlockers([]);
    setLaunchFields([]);
    try {
      const created = await useSessionStore.getState().createSession(req, spec003Client);
      if (req.project_id != null) rememberSessionStart(req.project_id, flowLaunch ? req.flow_id ?? null : null);
      onCreated(created);
      onClose();
    } catch (err: unknown) {
      const refused = isDisclaimerRequired(err);
      if (refused) await useDisclaimerStore.getState().load();
      const latest = useDisclaimerStore.getState().view;
      const fields = err instanceof Spec002ApiError ? err.fields : [];
      const atRepeat = fields.length > 0 && fields.every((f) => isRepeatField(f.field));
      setLaunchFields(fields);
      // A branch the start would not make (one appeared, or its start went): read that folder's
      // branches again so its picker checks the name against them.
      const refusedNew = fields.flatMap((f) => (f.field.startsWith(NEW_BRANCH_FIELD) ? [{ folderId: f.field.slice(NEW_BRANCH_FIELD.length), field: f }] : []));
      for (const folderId of new Set(refusedNew.map((r) => r.folderId))) readBranches(folderId);
      // What only the daemon can check stays under the name, and Start stays off, until a draft changes.
      const daemonOnly = refusedNew.filter((r) => DAEMON_ONLY_NEW_BRANCH_CODES.has(r.field.code));
      setNewBranchRefusals(daemonOnly.length === 0 ? null : {
        drafts: JSON.stringify(newBranchByFolderId),
        byFolderId: Object.fromEntries(daemonOnly.map((r) => [r.folderId, r.field.message])),
      });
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

  // One close handler for the form's life: a new one each render would put the dialog's Escape
  // listener after an open menu's, so Escape in the YOLO menu after a switch closed the form too.
  const closeGuardRef = useRef({ submitting, impactOpen, onClose });
  useEffect(() => {
    closeGuardRef.current = { submitting, impactOpen, onClose };
  }, [submitting, impactOpen, onClose]);
  const handleOpenChange = useCallback((nextOpen: boolean): void => {
    const guard = closeGuardRef.current;
    if (!nextOpen && !guard.submitting && !guard.impactOpen) guard.onClose();
  }, []);

  const footerHarnessIds = sessionHarnessIds(agents, flowLaunch ? agentNodes : [], flowLaunch ? [] : turns.flatMap((t) => t.agentNames));

  return (
    <>
      <Dialog open onOpenChange={handleOpenChange}>
        <DialogContent
          testId="new-session-modal"
          showCloseButton={false}
          className="max-h-[90vh] max-w-3xl"
        >
          <DialogHeader className="flex-row items-center justify-between gap-4 pr-5">
            <DialogTitle className="text-popover-foreground">
              {tr('newSession.title')}
            </DialogTitle>
            <Button variant="ghost" size="icon-sm" onClick={onClose} disabled={submitting} ariaLabel={tr('newSession.close')}>
              <Icon name="x" className="size-4" />
            </Button>
          </DialogHeader>

          <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col">
            <div className="min-h-0 flex-1 space-y-6 overflow-y-auto px-5 py-5">
              <div className="space-y-3">
                  <label className="block">
                    <span className={LABEL_CLASS}>{tr('newSession.project')}</span>
                    <select
                      {...part('field')}
                      data-testid="new-session-project"
                      value={projectId}
                      autoFocus={arrivedBrief !== null && initialMatchedProject === undefined}
                      onChange={(e) => {
                        const nextId = e.target.value;
                        setProjectId(nextId);
                        setSelectedSpecId('');
                        setSelectedSpecVersion(null);
                        resetLaunch();
                        // Until the person picks a flow, it follows the project: its last flow, else none.
                        const remembered = userPickedFlowRef.current ? null : rememberedFlowFor(memory, nextId, knownFlowIds);
                        if (remembered !== null || autoFlowRef.current) {
                          autoFlowRef.current = remembered !== null;
                          flowLaunchRef.current = remembered !== null;
                          setFlowLaunch(remembered !== null);
                          setSelectedFlowId(remembered ?? selectedTemplateDoc?.config.flow_id ?? null);
                        }
                        const matched = projects.find((p) => p.id === nextId && p.available !== false);
                        if (matched !== undefined && seededProjectIdRef.current !== matched.id) {
                          seededProjectIdRef.current = matched.id;
                          seededFolderCountRef.current = matched.linked_folders.length;
                          userEditedBranchIdsRef.current = new Set();
                          setCheckedFolderIds(defaultCheckedFolderIds(matched));
                          setTargetBranchByFolderId(defaultBranchMap(matched));
                          setUserEditedBranchIds(new Set());
                          setLocalBranchesByFolderId({});
                          setNewBranchByFolderId({});
                        }
                        if (!userToggledYoloRef.current && matched?.settings?.yolo_defaults !== undefined && matched.settings.yolo_defaults !== null) {
                          setYoloEnabled(matched.settings.yolo_defaults);
                        }
                      }}
                      className={`${FIELD_CLASS} mt-1 w-full`}
                    >
                      <option value="">{tr('newSession.chooseProject')}</option>
                      {projects.map((p) => (
                        <option key={p.id} value={p.id} disabled={p.available === false}>
                          {p.available === false ? `${p.name} — ${tr('newSession.folderUnavailable')}` : p.name}
                        </option>
                      ))}
                    </select>
                  </label>

              <div className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className={LABEL_CLASS}>{`${tr('newSession.spec')} / `}<TermHint term="brief" /></span>
                  <div {...part('toggle-group')} role="group" aria-label={tr('newSession.briefSource')} className="inline-flex rounded-md border border-border bg-muted p-0.5">
                    <button {...part('toggle-item', { state: { pressed: briefSourceMode === 'brief' } })} type="button" data-testid="new-session-brief-mode-typed" aria-pressed={briefSourceMode === 'brief'} onClick={() => setBriefSourceMode('brief')} className={briefSourceMode === 'brief' ? 'rounded-sm bg-card px-2 py-0.5 text-2xs font-medium text-foreground shadow-xs' : 'cursor-pointer rounded-sm px-2 py-0.5 text-2xs text-muted-foreground transition-colors hover:text-foreground'}>{tr('newSession.typedBrief')}</button>
                    <button {...part('toggle-item', { state: { pressed: briefSourceMode === 'spec' } })} type="button" data-testid="new-session-brief-mode-spec" aria-pressed={briefSourceMode === 'spec'} onClick={() => { setBriefSourceMode('spec'); if (selectedSpecId.length > 0) setSkipSpecTurn(true); }} className={briefSourceMode === 'spec' ? 'rounded-sm bg-card px-2 py-0.5 text-2xs font-medium text-foreground shadow-xs' : 'cursor-pointer rounded-sm px-2 py-0.5 text-2xs text-muted-foreground transition-colors hover:text-foreground'}>{tr('newSession.linkSpec')}</button>
                  </div>
                </div>
                {briefSourceMode === 'brief' ? (
                  <textarea
                    {...part('field')}
                    rows={3}
                    aria-label={`${tr('newSession.spec')} / ${tr('glossary.brief.label')}`}
                    data-testid="new-session-brief"
                    value={brief}
                    autoFocus={arrivedBrief === null}
                    onChange={(e) => setBrief(e.target.value)}
                    onKeyDown={(e): void => {
                      // Cmd/Ctrl+Enter starts from the brief; a plain Enter is a new line.
                      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                        e.preventDefault();
                        e.currentTarget.form?.requestSubmit();
                      }
                    }}
                    placeholder={tr('newSession.briefPlaceholder')}
                    className={`${FIELD_CLASS} h-auto w-full py-2`}
                  />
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

              <label className="block">
                <span className={LABEL_CLASS}>{tr('glossary.flow.label')}</span>
                <select
                  {...part('field')}
                  data-testid="new-session-flow-select"
                  value={flowLaunch && selectedFlowId !== null ? selectedFlowId : ''}
                  onChange={(e) => {
                    const nextId = e.target.value;
                    userPickedTemplateRef.current = true;
                    userPickedFlowRef.current = true;
                    autoFlowRef.current = false;
                    flowLaunchRef.current = nextId.length > 0;
                    setFlowLaunch(nextId.length > 0);
                    setSelectedFlowId(nextId.length > 0 ? nextId : (selectedTemplateDoc?.config.flow_id ?? null));
                    resetLaunch();
                  }}
                  className={`${FIELD_CLASS} mt-1 w-full`}
                >
                  <option value="">{tr('newSession.turnsFromTemplate')}</option>
                  {flowGroups.map((group) => (
                    <optgroup key={group.key} label={tr(group.key)}>
                      {group.flows.map((f) => (
                        <option key={f.id} value={f.id}>{f.name}</option>
                      ))}
                    </optgroup>
                  ))}
                </select>
                {flowFromPlugin !== null ? (
                  <span data-testid="new-session-flow-source" className="mt-1 block text-2xs text-muted-foreground">{tr('newSession.fromPlugin', { name: flowFromPlugin })}</span>
                ) : null}
              </label>
            </div>

            <div>
            <button
              {...part('row')}
              type="button"
              aria-expanded={moreShown}
              aria-controls={moreId}
              data-testid="new-session-more-options"
              onClick={toggleMore}
              className="flex w-full items-center gap-2 rounded-md px-1 py-1 text-left text-xs transition-colors hover:bg-accent"
            >
              <span className="shrink-0 font-medium text-foreground">{tr('newSession.moreOptions')}</span>
              {refusalInside.length > 0 && !moreShown ? (
                <span data-testid="new-session-more-refusal" className="min-w-0 flex-1 truncate text-status-error">{tr('newSession.moreOptionsNeedChange')}</span>
              ) : (
                <span data-testid="new-session-more-summary" className="min-w-0 flex-1 truncate text-muted-foreground">
                  {[tr('newSession.titledAs', { title: sessionTitle }), flowLaunch ? null : selectedTemplateDoc?.config.name].filter((x) => x != null && x !== sessionTitle).join(' · ')}
                </span>
              )}
              <Icon name="chevron-down" className={`size-3.5 shrink-0 text-muted-foreground transition-transform ${moreShown ? 'rotate-180' : ''}`} aria-hidden="true" />
            </button>

            <div id={moreId} hidden={!moreShown} data-testid="new-session-more" className="mt-4 space-y-6">
            <div className="space-y-3">
              <label className="block">
                <span className={LABEL_CLASS}>{tr('newSession.sessionTitle')}</span>
                <input
                  {...part('field')}
                  type="text"
                  data-testid="new-session-title"
                  value={title}
                  onChange={(e) => { setTitle(e.target.value); }}
                  placeholder={autoTitle}
                  className={`${FIELD_CLASS} mt-1 w-full`}
                />
              </label>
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
              {sizesTheFlow ? <AppetiteChoiceField value={appetite} onChange={setAppetite} preRun={preRun} /> : null}
              {preRun !== null && flowSteps.some((s) => s.step_mode === 'per_card_loop') ? <PreRunEstimate answer={preRun} /> : null}
            </div>

            {flowLaunch ? (
              <NewSessionFlowLaunchSection
                selectedFlowId={selectedFlowId}
                selectedFlow={selectedFlow}
                resolvedFlows={resolvedFlows}
                agents={agents}
                agentNodes={agentNodes}
                activeSwitches={activeSwitches}
                chosenProject={chosenProject}
                checkedFolderIds={checkedFolderIds}
                spec002Client={spec002Client}
                choices={choices}
                preflight={preflight}
                preflightRefusal={preflightRefusal}
                inputFields={inputFields}
                hasSpecStep={hasSpecStep}
                hasCardsStep={hasCardsStep}
                carriedPauses={carriedPauses}
                missingIdentity={missingIdentity}
                launchSummary={launchSummary}
                showChange={showChange}
                launchFields={launchFields}
                isNodeOff={isNodeOff}
                onUpdateChoices={setChoices}
                onGivenChange={(given, typed): void => { givenTypedRef.current = typed; setChoices((c) => ({ ...c, given_values: given })); }}
                onRecheckIdentity={recheckIdentity}
                onToggleShowChange={(): void => { setShowChange((prev) => !prev); }}
                onClearLaunchFields={(): void => { setLaunchFields([]); }}
              />
            ) : (
              <NewSessionTemplateSection
                templates={templates}
                selectedTemplateId={selectedTemplateId}
                selectedTemplateDoc={selectedTemplateDoc}
                templateFromPlugin={templateFromPlugin}
                templatesLoadError={templatesLoadError}
                agents={agents}
                resolvedFlows={resolvedFlows}
                spec003Client={spec003Client}
                onSelectTemplate={handleSelectTemplate}
                onSelectCustom={handleSelectCustom}
                onTemplateImported={handleTemplateImported}
              />
            )}

            <NewSessionFoldersSection
              chosenProject={chosenProject}
              selectedFlowProducesCode={selectedFlowProducesCode}
              checkedFolderIds={checkedFolderIds}
              folderIdentityOverview={folderIdentity.overview}
              folderScopeError={folderScopeError}
              shownTiming={shownTiming}
              timingSource={timingSource}
              targetBranchByFolderId={targetBranchByFolderId}
              localBranchesByFolderId={localBranchesByFolderId}
              storeFolderBranches={storeFolderBranches}
              branchErrorByFolderId={branchErrorByFolderId}
              newBranchByFolderId={newBranchByFolderId}
              newBranchRefusalByFolderId={refusalByFolderId}
              newBranchBlocked={newBranchBlock !== undefined && newBranchBlock.draft.name.length > 0}
              onChangeNewBranch={(folderId, draft): void => {
                setNewBranchByFolderId(({ [folderId]: _was, ...rest }) => (draft === null ? rest : { ...rest, [folderId]: draft }));
              }}
              onToggleFolder={(folderId, checked): void => {
                setCheckedFolderIds((prev) => {
                  const next = new Set(prev);
                  if (checked) next.add(folderId);
                  else next.delete(folderId);
                  return next;
                });
              }}
              onChangeTiming={setTimingOverride}
              onChangeTargetBranch={(folderId, branch): void => {
                userEditedBranchIdsRef.current.add(folderId);
                setUserEditedBranchIds((prev) => {
                  if (prev.has(folderId)) return prev;
                  const next = new Set(prev);
                  next.add(folderId);
                  return next;
                });
                setTargetBranchByFolderId((prev) => ({ ...prev, [folderId]: branch }));
              }}
              onRetryFolderBranches={(folderId): void => {
                setBranchErrorByFolderId(({ [folderId]: _cleared, ...rest }) => rest);
                readBranches(folderId);
              }}
            />

            {!flowLaunch ? (
              <NewSessionTurnsSection
                turns={turns}
                agents={agents}
                onAddTurn={addDraftTurn}
                onUpdateTurn={updateDraft}
                onRemoveTurn={removeDraftTurn}
                onToggleTurnAgent={toggleTurnAgent}
              />
            ) : null}

            </div>
            </div>

            {launchError !== null ? (
              <Alert variant="destructive" testId="new-session-launch-error">
                <AlertDescription>
                  <span>{launchError}</span>
                  {(() => {
                    const seen = new Set<string>([launchError.trim()]);
                    const details: string[] = [];
                    for (const field of launchFields) {
                      if (isRepeatField(field.field)) continue;
                      const msg = field.message.trim();
                      if (msg.length > 0 && !seen.has(msg)) {
                        seen.add(msg);
                        details.push(msg);
                      }
                    }
                    return details.length > 0 ? (
                      <ul
                        className="mt-1 list-disc space-y-0.5 pl-4"
                        data-testid="new-session-launch-error-fields"
                      >
                        {details.map((msg) => (
                          <li key={msg}>{msg}</li>
                        ))}
                      </ul>
                    ) : null;
                  })()}
                  {launchIdentityBlockers.length > 0 ? <IdentityBlockerList blockers={launchIdentityBlockers} testId="new-session-launch-identity" /> : null}
                </AlertDescription>
              </Alert>
            ) : null}
          </div>

          {needsDisclaimer ? <ExecutionDisclaimerPanel className="border-t border-border px-5 py-4" /> : null}

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border px-5 py-3">
            <div className="flex flex-wrap items-center gap-3">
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
                <span data-testid="new-session-project-defaults" className="text-2xs text-muted-foreground">
                  {tr('newSession.author', { mode: tr(chosenProject.settings.commit_author_mode === 'KeepAgentName' ? 'session.commitAuthor.keepAgentName' : 'session.commitAuthor.useGitConfig') })}
                </span>
              ) : null}
              <EnvironmentStartLine projectId={chosenProject?.id ?? null} harnessIds={footerHarnessIds} />
              <PlanPreviewLine harnessIds={footerHarnessIds} />
              {!hasChosenProject ? (
                <p data-testid="new-session-project-hint" className="text-2xs text-muted-foreground">
                  {tr('newSession.selectProject')}
                </p>
              ) : null}
            </div>
            {/* Its own line when the info above takes the row (wide fonts): still at the right. */}
            <div data-testid="new-session-actions" className="ml-auto flex items-center gap-2">
              <Button variant="ghost" onClick={onClose} disabled={submitting}>
                {tr('ui.common.cancel')}
              </Button>
              <Button type="submit" variant="primary" testId="new-session-submit" disabled={cannotStart} title={startOffReason} autoFocus={arrivedBrief !== null && initialMatchedProject !== undefined}>
                {tr('newSession.start')}
              </Button>
            </div>
          </div>
          </form>
        </DialogContent>
      </Dialog>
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
    </>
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
