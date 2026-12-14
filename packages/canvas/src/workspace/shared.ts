import type {
  FolderAccessMode,
  LinkedFolder,
  LinkedFolderInput,
  Project,
  ProjectSpecStatus,
} from '@prometheon/contracts';
import { Spec002ApiError, mapApiErrorsToFields } from '@prometheon/domain';
import type { BadgeTone } from '@prometheon/ui';

export interface StatusDisplayMeta {
  readonly label: string;
  readonly tone: BadgeTone;
}

export interface ExtractedSubmissionError {
  readonly errorMessage: string;
  readonly fieldErrors: Record<string, string>;
}

export const TEXT_INPUT_BASE_CLASS: string =
  'h-9 w-full rounded-lg border bg-card px-3 text-sm text-card-foreground placeholder:text-muted-foreground transition-colors focus:outline-none focus:ring-2 disabled:cursor-not-allowed disabled:border-border disabled:bg-muted disabled:text-muted-foreground';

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

export function linkedFolderToInput(folder: LinkedFolder): LinkedFolderInput {
  return {
    id: folder.id,
    path: folder.path,
    label: folder.label,
    is_primary_output: folder.is_primary_output,
    access: folder.access,
    description: folder.description,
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
      errorMessage: err.detail,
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
    errorMessage: 'An unexpected error occurred.',
    fieldErrors: {},
  };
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
