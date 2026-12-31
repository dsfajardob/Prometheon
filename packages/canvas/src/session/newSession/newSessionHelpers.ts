import { clearPluginSwitch, setPluginSwitch } from '@prometheon/contracts';
import type {
  AgentProfile,
  AssetKind,
  CreateSessionRequest,
  DisabledImpactSeverity,
  FlowGraph,
  FolderPreflightStatus,
  LinkedFolder,
  NodeId,
  OutputKind,
  PluginId,
  Project,
  SessionAttachment,
  SessionNodeOverride,
  SessionPreflightResponse,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  TurnOutputRequirement,
} from '@prometheon/contracts';
import {
  computeSessionTemplateHasCardsContract,
  isYoloOn,
  useAppSettingsStore,
} from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';

/** What the start checks said: the daemon's answer, or why it refused these choices (a 422). */
export type CheckOutcome =
  | { readonly answer: SessionPreflightResponse; readonly refusal: null }
  | { readonly answer: null; readonly refusal: string };

export interface EditableTurnDraft {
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

export const CUSTOM_PRESET_ID: string = 'custom';
export const LABEL_CLASS: string = 'text-xs font-medium text-muted-foreground';

/** The launch choices a flow launch adds to the request; title, brief and turns are unused. */
export const EMPTY_CHOICES: CreateSessionRequest = { title: '', brief: '', yolo_enabled: false, turns: [] };

/** How long the checks wait after the last letter of a typed value before running again. */
export const GIVEN_RECHECK_DELAY_MS: number = 300;

export const IMPACT_BY_STATUS: Readonly<Record<FolderPreflightStatus, DisabledImpactSeverity>> = {
  Fail: 'breaks_flow',
  Warn: 'changes_flow',
  Pass: 'no_effect',
};

/** The daemon's limits on the files of one launch. */
const MAX_ATTACHMENTS = 10;
const MAX_ATTACHMENT_BYTES = 10 * 1024 * 1024;

export function setSessionNodeSwitch(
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
export function seedYoloEnabled(project: boolean | null | undefined, flowDefault: boolean): boolean {
  return project ?? (flowDefault || isYoloOn(useAppSettingsStore.getState().settings.default_yolo ?? {}));
}

/** The longest title taken from a brief, ellipsis included. */
export const DERIVED_TITLE_MAX_CHARS = 60;

export interface SessionTitleSources {
  /** What the person typed as the title; blank means "make one". */
  readonly typed: string;
  readonly brief: string;
  readonly specTitle?: string | undefined;
  /** The chosen flow's name, or the chosen template's. */
  readonly flowOrTemplateName?: string | undefined;
  /** Used only when every other source is blank, so the title is never empty. */
  readonly fallback: string;
}

function clipTitle(line: string): string {
  const chars = Array.from(line);
  if (chars.length <= DERIVED_TITLE_MAX_CHARS) return line;
  const cut = chars.slice(0, DERIVED_TITLE_MAX_CHARS - 1).join('');
  // The cut keeps a whole word when the next letter is a space; else it ends at the last space it holds.
  const endsOnWord = /\s/u.test(chars[DERIVED_TITLE_MAX_CHARS - 1] ?? '');
  const space = cut.lastIndexOf(' ');
  return `${(endsOnWord || space < DERIVED_TITLE_MAX_CHARS / 2 ? cut : cut.slice(0, space)).trimEnd()}…`;
}

/**
 * The session's title: the typed one, else the first nonblank line of the brief (cut at 60
 * characters, on a word when it can), else the linked spec's name, else the flow's or template's
 * name, else `fallback`. Never empty while `fallback` is not.
 */
export function deriveSessionTitle(sources: SessionTitleSources): string {
  const typed = sources.typed.trim();
  if (typed.length > 0) return typed;
  const line = sources.brief.split(/\r?\n/u).map((l) => l.trim()).find((l) => l.length > 0);
  if (line !== undefined) return clipTitle(line);
  for (const name of [sources.specTitle, sources.flowOrTemplateName]) {
    const trimmed = name?.trim() ?? '';
    if (trimmed.length > 0) return trimmed;
  }
  return sources.fallback.trim();
}

export function isWritableGitFolder(f: LinkedFolder): boolean {
  return f.access === 'ReadWrite' && f.is_git_repo !== false && f.link_status !== 'NonGit' && f.link_status !== 'NotFound' && f.link_status !== 'NotWritable';
}

const APP_BRANCH_PREFIX = 'prometheon/';
const DETACHED_SHA_RE = /^[0-9a-f]{7,40}$/i;

/**
 * Whether `branch` is a valid local delivery target (never detached `HEAD`, reftable dummy
 * `.invalid`, a `prometheon/*` app branch, or an unverified detached SHA). When `knownBranches`
 * has loaded from `/branches`, the candidate must appear in that list.
 */
export function isUsableTargetBranch(
  branch: string | null | undefined,
  knownBranches?: readonly string[],
): boolean {
  const trimmed = branch?.trim() ?? '';
  if (trimmed.length === 0) return false;
  if (
    trimmed === 'HEAD' ||
    trimmed === '.invalid' ||
    trimmed.startsWith(APP_BRANCH_PREFIX)
  ) {
    return false;
  }
  if (knownBranches !== undefined) {
    return knownBranches.includes(trimmed);
  }
  return !DETACHED_SHA_RE.test(trimmed);
}

export function defaultCheckedFolderIds(project: Project | undefined): Set<string> {
  return new Set((project?.linked_folders ?? []).filter((f) => f.link_status !== 'NotFound').map((f) => f.id));
}

export function defaultBranchMap(
  project: Project | undefined,
  knownBranchesByFolderId?: Readonly<Record<string, readonly string[]>>,
): Record<string, string> {
  return Object.fromEntries(
    (project?.linked_folders ?? []).map((f) => {
      if (f.is_git_repo === false || f.link_status === 'NonGit' || f.link_status === 'NotFound') {
        return [f.id, ''];
      }
      const known = knownBranchesByFolderId?.[f.id];
      const candidate = f.default_target_branch ?? f.git_branch;
      return [f.id, isUsableTargetBranch(candidate, known) ? (candidate?.trim() ?? '') : ''];
    }),
  );
}

export function attachmentKind(mime: string): AssetKind {
  if (mime.startsWith('image/')) return 'Image';
  if (mime.startsWith('video/')) return 'Video';
  return mime.startsWith('text/') ? 'Text' : 'Binary';
}

/** Why these files cannot be added to the `held` ones, or null when they can. */
export function attachmentLimitError(held: number, files: readonly File[]): string | null {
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

export function buildCustomBlankTurnDraft(): EditableTurnDraft {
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

export function enrichTemplateDocument(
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

export function mapTemplateConfigToTurnDrafts(
  config: SessionTemplateConfigFile,
  agents: readonly AgentProfile[],
  fallbackAgents: readonly AgentProfile[] = [],
): readonly EditableTurnDraft[] {
  const agentById = new Map<string, AgentProfile>();
  for (const agent of fallbackAgents) {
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
