import type {
  AgentCategory,
  AgentProfile,
  CreateAgentProfileRequest,
  HarnessId,
  HarnessOverview,
  LogLineEntry,
  ProjectId,
  RunId,
  RunStatus,
  TrialRunView,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  mapApiErrorsToFields,
  useAgentRosterStore,
} from '@prometheon/domain';
import type { MessageKey } from '@prometheon/ui';
import { extractSubmissionError } from '../shared';

export type AgentScopeFilter = 'all' | 'global' | 'project';
export type AgentViewMode = 'cards' | 'list';
export type AgentCategoryFilter = 'All' | AgentCategory;

export interface ActiveTrialState {
  readonly runId: RunId;
  readonly agent: AgentProfile;
  readonly initialStatus: RunStatus;
  readonly view: TrialRunView | null;
  readonly logs: readonly LogLineEntry[];
  readonly errorMessage: string | null;
}

export type EditorState =
  | { readonly mode: 'create'; readonly draftAgent?: AgentProfile | undefined }
  | { readonly mode: 'edit'; readonly agent: AgentProfile };

export interface ProviderStripEntry {
  readonly id: HarnessId;
  readonly displayName: string;
  readonly installed: boolean;
  readonly version: string | null;
  readonly versionNotice: string | null;
}

export const SCOPE_FILTER_OPTIONS: readonly {
  readonly id: AgentScopeFilter;
  readonly label: MessageKey;
}[] = [
  { id: 'all', label: 'agentsPage.all' },
  { id: 'global', label: 'agentsPage.scope.global' },
  { id: 'project', label: 'agentsPage.scope.project' },
];

export const CATEGORY_DISPLAY_ORDER: readonly AgentCategory[] = [
  'Cli',
  'Dev',
  'Artist',
  'Product',
  'Qa',
  'Research',
  'Writer',
  'None',
];

export const CORE_FILTER_CATEGORIES: readonly AgentCategory[] = [
  'Cli',
  'Dev',
  'Artist',
  'Product',
  'Qa',
];

function nonEmptyOrNull(text: string | null | undefined): string | null {
  const trimmed = text?.trim() ?? '';
  return trimmed.length > 0 ? trimmed : null;
}

export function buildProviderStripEntries(
  harnesses: readonly HarnessOverview[],
): readonly ProviderStripEntry[] {
  return harnesses.map((entry) => ({
    id: entry.descriptor.harness_id,
    displayName:
      entry.descriptor.display_name.trim().length > 0
        ? entry.descriptor.display_name
        : entry.descriptor.harness_id,
    installed: entry.detection.installed,
    version:
      entry.detection.version !== undefined &&
      entry.detection.version !== null &&
      entry.detection.version.trim().length > 0
        ? entry.detection.version.trim()
        : null,
    versionNotice: nonEmptyOrNull(entry.detection.checked_version_notice),
  }));
}

/** `cli 2.1.0` -> `2.1.0`: the pill already names the CLI. */
export function formatProviderVersion(version: string): string {
  const parts = version.trim().split(/\s+/);
  const last = parts[parts.length - 1];
  return parts.length > 1 && last !== undefined && /\d/.test(last)
    ? last
    : version;
}

export function collectRosterErrorMessages(err: unknown): readonly string[] {
  if (err instanceof Spec002ApiError) {
    const messages: string[] = [];
    const trimmedDetail = err.detail.trim();
    if (trimmedDetail.length > 0) {
      messages.push(trimmedDetail);
    }
    for (const fieldErr of err.fields) {
      const msg = fieldErr.message.trim();
      if (msg.length > 0 && !messages.includes(msg)) {
        messages.push(msg);
      }
    }
    return messages.length > 0
      ? messages
      : [`Request failed with HTTP ${String(err.status)}.`];
  }
  const extracted = extractSubmissionError(err);
  const messages: string[] = [extracted.errorMessage];
  for (const fieldMsg of Object.values(extracted.fieldErrors)) {
    const trimmed = fieldMsg.trim();
    if (trimmed.length > 0 && !messages.includes(trimmed)) {
      messages.push(trimmed);
    }
  }
  return messages;
}

export function extractFormErrors(err: unknown): Record<string, string> {
  if (err instanceof Spec002ApiError) {
    const mapped = mapApiErrorsToFields(err.fields);
    if (Object.keys(mapped).length > 0) {
      return mapped;
    }
    return {
      _form:
        err.detail.trim().length > 0
          ? err.detail.trim()
          : `Request failed with HTTP ${String(err.status)}.`,
    };
  }
  const extracted = extractSubmissionError(err);
  if (Object.keys(extracted.fieldErrors).length > 0) {
    return extracted.fieldErrors;
  }
  return { _form: extracted.errorMessage };
}

export function filterAgentsByScope(
  agents: readonly AgentProfile[],
  projectId: ProjectId | null,
  scopeFilter: AgentScopeFilter,
): readonly AgentProfile[] {
  if (projectId === null) {
    return agents.filter(
      (agent) => agent.project_id === undefined || agent.project_id === null,
    );
  }

  const inWorkspaceScope = agents.filter((agent) => {
    const owner = agent.project_id ?? null;
    return owner === null || owner === projectId;
  });

  switch (scopeFilter) {
    case 'all':
      return inWorkspaceScope;
    case 'global':
      return inWorkspaceScope.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      );
    case 'project':
      return inWorkspaceScope.filter((agent) => agent.project_id === projectId);
    default:
      return scopeFilter satisfies never;
  }
}

function escapeRegExp(raw: string): string {
  return raw.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function harnessMatchesDescription(
  description: string,
  harness: HarnessOverview,
): boolean {
  const candidates = new Set<string>([
    harness.descriptor.harness_id.trim(),
    harness.descriptor.binary_name.trim(),
    harness.descriptor.display_name.trim(),
  ]);

  for (const candidate of candidates) {
    if (candidate.length === 0) {
      continue;
    }
    if (new RegExp(`(?<!\\w)${escapeRegExp(candidate)}(?!\\w)`, 'i').test(description)) {
      return true;
    }
  }
  return false;
}

export function resolveProviderFromDescription(
  description: string,
  harnesses: readonly HarnessOverview[],
): HarnessId {
  for (const harness of harnesses) {
    if (
      harness.detection.installed &&
      harnessMatchesDescription(description, harness)
    ) {
      return harness.descriptor.harness_id;
    }
  }

  const firstInstalled = harnesses.find((entry) => entry.detection.installed);
  return (
    firstInstalled?.descriptor.harness_id ??
    harnesses[0]?.descriptor.harness_id ??
    ''
  );
}

export function upsertAgentProfileInList(
  list: readonly AgentProfile[],
  profile: AgentProfile,
): readonly AgentProfile[] {
  const exists = list.some((item) => item.id === profile.id);
  return exists
    ? list.map((item) => (item.id === profile.id ? profile : item))
    : [...list, profile];
}

export function upsertAgentInRosterStore(profile: AgentProfile): void {
  useAgentRosterStore.setState((state) => ({
    agents: [...upsertAgentProfileInList(state.agents, profile)],
    errorMessage: null,
    fieldErrors: {},
  }));
}

export function collectStoreAgentErrors(): readonly string[] {
  const storeState = useAgentRosterStore.getState();
  const messages: string[] = [];
  if (
    storeState.errorMessage !== null &&
    storeState.errorMessage.trim().length > 0
  ) {
    messages.push(storeState.errorMessage.trim());
  }
  for (const fieldMsg of Object.values(storeState.fieldErrors)) {
    const trimmed = fieldMsg.trim();
    if (trimmed.length > 0 && !messages.includes(trimmed)) {
      messages.push(trimmed);
    }
  }
  return messages;
}

export async function readUploadedJsonFile(file: File): Promise<string> {
  if (typeof file.text === 'function') {
    return await file.text();
  }
  return await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = (): void => {
      resolve(typeof reader.result === 'string' ? reader.result : '');
    };
    reader.onerror = (): void => {
      reject(new Error('Failed to read the selected JSON file.'));
    };
    reader.readAsText(file);
  });
}

export function triggerJsonFileDownload(fileName: string, jsonContent: string): void {
  if (
    typeof document === 'undefined' ||
    typeof Blob === 'undefined' ||
    typeof URL === 'undefined' ||
    typeof URL.createObjectURL !== 'function'
  ) {
    return;
  }
  const blob = new Blob([jsonContent], { type: 'application/json' });
  const objectUrl = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = objectUrl;
  anchor.download = fileName;
  anchor.style.display = 'none';
  document.body.appendChild(anchor);
  try {
    anchor.click();
  } finally {
    anchor.remove();
    if (typeof URL.revokeObjectURL === 'function') {
      URL.revokeObjectURL(objectUrl);
    }
  }
}

export function toUpdatePayload(
  payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
): UpdateAgentProfileRequest {
  return {
    name: payload.name,
    role: payload.role,
    avatar_cas_hash: payload.avatar_cas_hash ?? null,
    runtime: payload.runtime,
    output_contract: payload.output_contract,
    budgets: payload.budgets,
    ui_meta: payload.ui_meta ?? null,
  };
}
