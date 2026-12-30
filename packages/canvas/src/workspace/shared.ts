import { isSafeRelativePath, validateFolderAssetRules } from '@prometheon/contracts';
import type {
  FolderAccessMode,
  FolderAssetRules,
  LinkedFolder,
  LinkedFolderInput,
  Project,
  ProjectSpecStatus,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  collectFieldErrorMessages,
  formatApiDetailWithUnkeyedFields,
  mapApiErrorsToFields,
} from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { BadgeTone, MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface StatusDisplayMeta {
  readonly label: string;
  readonly tone: BadgeTone;
}

export interface ExtractedSubmissionError {
  readonly errorMessage: string;
  readonly fieldErrors: Record<string, string>;
}

export const TEXT_INPUT_BASE_CLASS: string =
  'h-8 w-full rounded-md border bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:outline-none focus:ring-2 disabled:cursor-not-allowed disabled:opacity-50';

export const TEXT_INPUT_NORMAL_BORDER: string =
  'border-input hover:border-border-strong focus:border-ring focus:ring-ring/25';

export const TEXT_INPUT_ERROR_BORDER: string =
  'border-status-error/70 focus:border-status-error focus:ring-status-error/25';

export function buildInputClassName(
  hasError: boolean,
  extraClassName?: string,
): string {
  const borderClass = hasError
    ? TEXT_INPUT_ERROR_BORDER
    : TEXT_INPUT_NORMAL_BORDER;
  if (extraClassName !== undefined && extraClassName.length > 0) {
    return `${TEXT_INPUT_BASE_CLASS} ${borderClass} ${extraClassName}`;
  }
  return `${TEXT_INPUT_BASE_CLASS} ${borderClass}`;
}

export function formatUtcTimestamp(utcMs: number): string {
  if (!Number.isFinite(utcMs) || utcMs <= 0) {
    return '—';
  }
  const iso = new Date(utcMs).toISOString();
  return `${iso.slice(0, 10)} ${iso.slice(11, 16)} UTC`;
}

export function getPrimaryFolder(project: Project): LinkedFolder | undefined {
  return (
    project.linked_folders.find((folder) => folder.is_primary_output) ??
    project.linked_folders.find((folder) => folder.path === project.root_path)
  );
}

export function sortProjectsByRecency(
  projects: readonly Project[],
): readonly Project[] {
  return [...projects].sort((a, b) => {
    if (b.updated_at_utc_ms !== a.updated_at_utc_ms) {
      return b.updated_at_utc_ms - a.updated_at_utc_ms;
    }
    return a.name.localeCompare(b.name);
  });
}

export function getSpecStatusMeta(
  status: ProjectSpecStatus,
): StatusDisplayMeta {
  switch (status) {
    case 'Draft':
      return { label: 'Draft', tone: 'neutral' };
    case 'InProgress':
      return { label: 'InProgress', tone: 'info' };
    case 'Done':
      return { label: 'Done', tone: 'success' };
    case 'Archived':
      return { label: 'Archived', tone: 'warning' };
    default:
      return status satisfies never;
  }
}

export function parseSpecStatus(raw: string): ProjectSpecStatus | null {
  switch (raw) {
    case 'Draft':
    case 'InProgress':
    case 'Done':
    case 'Archived':
      return raw;
    default:
      return null;
  }
}

export function getFolderAccessMeta(
  access: FolderAccessMode,
): StatusDisplayMeta {
  switch (access) {
    case 'ReadWrite':
      return { label: 'ReadWrite', tone: 'success' };
    case 'ReadOnly':
      return { label: 'ReadOnly', tone: 'neutral' };
    default:
      return access satisfies never;
  }
}

export function parseFolderAccessMode(raw: string): FolderAccessMode | null {
  switch (raw) {
    case 'ReadWrite':
    case 'ReadOnly':
      return raw;
    default:
      return null;
  }
}

/** Where a linked folder stands: the daemon's link status, else what its fields say. */
export type FolderLinkState = 'not_found' | 'not_writable' | 'non_git' | 'ready';

export function folderLinkState(folder: LinkedFolder): FolderLinkState {
  if (folder.link_status === 'NotFound') return 'not_found';
  if (folder.link_status === 'NotWritable') return 'not_writable';
  if (folder.link_status === 'NonGit') return 'non_git';
  if (folder.link_status === 'Ready') return 'ready';
  if (!folder.is_writable_on_disk && folder.access === 'ReadWrite') return 'not_writable';
  if (folder.is_git_repo === false || (folder.is_git_repo !== true && (folder.git_branch ?? '').trim().length === 0)) return 'non_git';
  return 'ready';
}

const LINK_TONES: Readonly<Record<FolderLinkState, BadgeTone>> = { not_found: 'danger', not_writable: 'danger', non_git: 'neutral', ready: 'success' };

export function getFolderLinkStatusMeta(folder: LinkedFolder): StatusDisplayMeta {
  const state = folderLinkState(folder);
  return { label: tr(`folderLink.${state}`), tone: LINK_TONES[state] };
}

export function normalizeIgnoredCopyPath(raw: string): string {
  return raw.trim().split(/[/\\]/).filter((seg) => seg.length > 0 && seg !== '.').join('/');
}

export function validateIgnoredCopyPath(raw: string): string | null {
  const t = raw.trim();
  if (t.length === 0) return tr('ignoredPath.empty');
  if (t.startsWith('/') || t.startsWith('\\') || /^[A-Za-z]:/.test(t)) return tr('ignoredPath.absolute');
  if (t.split(/[/\\]/).includes('..')) return tr('ignoredPath.parent');
  if (!isSafeRelativePath(t)) return tr('ignoredPath.invalid');
  const norm = normalizeIgnoredCopyPath(t);
  if (norm.length === 0) return tr('ignoredPath.invalid');
  if (norm.split('/').some((s) => s.toLowerCase() === '.git' || s.toLowerCase() === '.prometheon')) {
    return tr('ignoredPath.internal');
  }
  return null;
}

export function linkedFolderToInput(folder: LinkedFolder): LinkedFolderInput {
  return {
    id: folder.id, path: folder.path, label: folder.label, is_primary_output: folder.is_primary_output, access: folder.access, description: folder.description,
    ...(folder.default_target_branch !== undefined ? { default_target_branch: folder.default_target_branch } : {}),
    ...(folder.check_command !== undefined ? { check_command: folder.check_command } : {}),
    ...(folder.junit_report_path !== undefined ? { junit_report_path: folder.junit_report_path } : {}),
    ...(folder.preview_command !== undefined ? { preview_command: folder.preview_command } : {}),
    ...(folder.preview_path !== undefined ? { preview_path: folder.preview_path } : {}),
    ...(folder.proposed_preview_command !== undefined ? { proposed_preview_command: folder.proposed_preview_command } : {}),
    ...(folder.preview_command_read_at_utc_ms !== undefined ? { preview_command_read_at_utc_ms: folder.preview_command_read_at_utc_ms } : {}),
    ...(folder.preview_first_start_warned_at_utc_ms !== undefined ? { preview_first_start_warned_at_utc_ms: folder.preview_first_start_warned_at_utc_ms } : {}),
    ...(folder.hooks_enabled !== undefined ? { hooks_enabled: folder.hooks_enabled } : {}),
    ...(folder.allow_submodule_commits !== undefined ? { allow_submodule_commits: folder.allow_submodule_commits } : {}),
    ...(folder.ignored_files_to_copy !== undefined ? { ignored_files_to_copy: folder.ignored_files_to_copy } : {}),
    ...(folder.is_git_repo !== undefined ? { is_git_repo: folder.is_git_repo } : {}),
    ...(folder.link_status !== undefined ? { link_status: folder.link_status } : {}),
    ...(folder.asset_rules !== undefined ? { asset_rules: folder.asset_rules } : {}),
  };
}

/** The "MB" of a folder's largest asset file: one mebibyte, as the daemon's limits count it. */
export const ASSET_RULES_MB: number = 1024 * 1024;

/** What the folder dialog holds for a folder's asset rules: patterns one per line, a size in MB. */
export interface AssetRulesDraft {
  readonly assetPaths: string;
  readonly maxFileMb: string;
}

export interface CheckedAssetRules {
  /**
   * What saving sends: `{}` when nothing is set, which puts the folder back on the defaults (a save
   * that leaves `asset_rules` out keeps the stored rules).
   */
  readonly rules: FolderAssetRules;
  readonly pathsError: string | null;
  readonly sizeError: string | null;
  readonly ok: boolean;
}

export function assetRulesToDraft(rules: FolderAssetRules | null | undefined): AssetRulesDraft {
  const max = rules?.max_file_bytes;
  return {
    assetPaths: (rules?.asset_paths ?? []).join('\n'),
    maxFileMb: max === undefined || max === null ? '' : String(max / ASSET_RULES_MB),
  };
}

/** The rules a draft stands for, checked by the twin of the daemon's rules. */
export function checkAssetRulesDraft(draft: AssetRulesDraft): CheckedAssetRules {
  const paths = draft.assetPaths.split(/\r?\n/).map((line) => line.trim()).filter((line) => line.length > 0);
  const mb = draft.maxFileMb.trim();
  const rules: FolderAssetRules = {
    ...(paths.length > 0 ? { asset_paths: paths } : {}),
    ...(mb.length > 0 ? { max_file_bytes: Math.round(Number(mb) * ASSET_RULES_MB) } : {}),
  };
  const errors = validateFolderAssetRules(0, rules);
  const messageAt = (part: string): string | null => errors.find((e) => e.field.includes(`.${part}`))?.message ?? null;
  return {
    rules,
    pathsError: messageAt('asset_paths'),
    sizeError: messageAt('max_file_bytes'),
    ok: errors.length === 0,
  };
}

export function resolveOutputSinkPreview(
  rootPath: string,
  subdir: string,
): string {
  const normalizedRoot = rootPath.replace(/\/+$/, '');
  const trimmedSubdir = subdir.trim();
  if (trimmedSubdir.length === 0 || trimmedSubdir === '.') {
    return normalizedRoot.length > 0 ? normalizedRoot : rootPath;
  }
  const cleanSubdir = trimmedSubdir.replace(/^\.\/+/, '').replace(/^\/+/, '');
  return `${normalizedRoot}/${cleanSubdir}`;
}

export function extractSubmissionError(err: unknown): ExtractedSubmissionError {
  if (err instanceof Spec002ApiError) {
    return {
      errorMessage: formatApiDetailWithUnkeyedFields(err.detail, err.fields),
      fieldErrors: mapApiErrorsToFields(err.fields),
    };
  }
  if (err instanceof Error && err.message.trim().length > 0) {
    return {
      errorMessage: err.message,
      fieldErrors: {},
    };
  }
  return {
    errorMessage: tr('workspace.unexpectedError'),
    fieldErrors: {},
  };
}

/** Formats an API error with all field-level messages included for inline banners without per-field slots. */
export function formatSubmissionErrorWithFields(err: unknown): string {
  if (err instanceof Spec002ApiError) {
    const fieldMsgs = collectFieldErrorMessages(err.fields);
    const detail = err.detail.trim();
    if (fieldMsgs.length === 0) return detail || tr('workspace.unexpectedError');
    const extras = fieldMsgs.filter((m) => m !== detail);
    if (detail.length === 0) return fieldMsgs.join(' ');
    return extras.length > 0 ? `${detail}: ${extras.join(' ')}` : detail;
  }
  return extractSubmissionError(err).errorMessage;
}

/** Whether a server field key maps to the project form's root-folder input. */
export function isProjectRootErrorKey(key: string): boolean {
  return (
    key === 'root_path' ||
    key === 'path' ||
    key === 'linked_folders' ||
    (key.startsWith('linked_folders[') &&
      (key.endsWith(']') || key.endsWith('].path')))
  );
}

export interface ResolvedProjectFormErrors {
  readonly nameError: string | undefined;
  readonly rootPathError: string | undefined;
  readonly descriptionError: string | undefined;
  readonly subdirError: string | undefined;
  readonly bannerMessages: readonly string[];
}

/**
 * Maps server field errors onto the 4 New Project inputs (`root_path` also accepts folder-validation
 * keys such as `linked_folders[0].path` / `path`) and surfaces any remaining unmapped field
 * messages in the form banner so no validation reason is ever silently dropped.
 */
export function resolveProjectFormErrors(
  errorMessage: string | null,
  fieldErrors: Readonly<Record<string, string>>,
): ResolvedProjectFormErrors {
  const nameError = fieldErrors['name'];
  const descriptionError = fieldErrors['description'];
  const subdirError = fieldErrors['asset_output_subdir'];
  let rootPathError = fieldErrors['root_path'] ?? fieldErrors['path'];
  if (rootPathError === undefined) {
    for (const [key, value] of Object.entries(fieldErrors)) {
      if (isProjectRootErrorKey(key)) {
        rootPathError = value;
        break;
      }
    }
  }

  const seen = new Set<string>();
  const bannerMessages: string[] = [];
  const pushUnique = (raw: string | null | undefined): void => {
    const trimmed = raw?.trim() ?? '';
    if (trimmed.length > 0 && !seen.has(trimmed)) {
      seen.add(trimmed);
      bannerMessages.push(trimmed);
    }
  };
  pushUnique(errorMessage);
  for (const [key, value] of Object.entries(fieldErrors)) {
    if (
      key === 'name' ||
      key === 'description' ||
      key === 'asset_output_subdir' ||
      isProjectRootErrorKey(key)
    ) {
      continue;
    }
    pushUnique(value);
  }
  return { nameError, rootPathError, descriptionError, subdirError, bannerMessages };
}

export function mergeFieldErrors(
  propErrors: Readonly<Record<string, string>> | undefined,
  localErrors: Readonly<Record<string, string>>,
): Record<string, string> {
  return {
    ...(propErrors ?? {}),
    ...localErrors,
  };
}
