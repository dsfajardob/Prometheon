import type { Project } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';

export interface NativeFolderPickerOptions {
  readonly initialPath?: string | undefined;
  readonly title?: string | undefined;
}

export type NativeFolderPickResult =
  | { readonly kind: 'picked'; readonly path: string }
  | { readonly kind: 'cancelled' }
  | { readonly kind: 'busy' }
  | { readonly kind: 'fallback' };

type TauriInvokeFn = (
  cmd: string,
  args?: Readonly<Record<string, unknown>>,
) => Promise<unknown>;

const TAURI_INTERNALS_GLOBAL_KEY = '__TAURI_INTERNALS__' as const;

function hasTauriInternals(
  target: object,
): target is { readonly [TAURI_INTERNALS_GLOBAL_KEY]?: unknown } {
  return TAURI_INTERNALS_GLOBAL_KEY in target;
}

function hasInvokeProperty(
  target: object,
): target is { readonly invoke?: unknown } {
  return 'invoke' in target;
}

function readTauriInvoke(): TauriInvokeFn | null {
  const root: object = globalThis;
  if (!hasTauriInternals(root)) {
    return null;
  }
  const internals = root[TAURI_INTERNALS_GLOBAL_KEY];
  if (typeof internals !== 'object' || internals === null || !hasInvokeProperty(internals)) {
    return null;
  }
  const invokeCandidate = internals.invoke;
  if (typeof invokeCandidate !== 'function') {
    return null;
  }
  return (
    cmd: string,
    args?: Readonly<Record<string, unknown>>,
  ): Promise<unknown> =>
    Promise.resolve(
      Reflect.apply(
        invokeCandidate,
        internals,
        args === undefined ? [cmd] : [cmd, args],
      ),
    );
}

/** True when running inside the Tauri desktop WebView with IPC invoke available. */
export function isNativeFolderPickerAvailable(): boolean {
  return readTauriInvoke() !== null;
}

/**
 * Resolves the starting directory for project folder picking: an explicit path wins, else
 * the user's `workspace_root` setting when non-empty, else `undefined` (OS / daemon default).
 */
export function resolveDefaultWorkspaceInitialPath(
  explicitPath?: string | null,
): string | undefined {
  if (explicitPath !== undefined && explicitPath !== null) {
    const trimmed = explicitPath.trim();
    if (trimmed.length > 0) {
      return trimmed;
    }
  }
  const configured = useAppSettingsStore.getState().settings.workspace_root;
  if (typeof configured === 'string') {
    const trimmed = configured.trim();
    if (trimmed.length > 0) {
      return trimmed;
    }
  }
  return undefined;
}

/** Derives a human-friendly project/folder display name from an absolute path. */
export function deriveFolderName(folderPath: string): string {
  const trimmed = folderPath.trim().replace(/[\\/]+$/, '');
  if (trimmed.length === 0) {
    return 'root';
  }
  const parts = trimmed.split(/[\\/]/).filter((piece) => piece.length > 0);
  const last = parts[parts.length - 1];
  return last !== undefined && last.length > 0 ? last : trimmed;
}

/** Normalizes a local folder path for equality checks (strips non-root trailing slashes). */
export function normalizeFolderPath(folderPath: string): string {
  const trimmed = folderPath.trim();
  if (trimmed.length === 0) {
    return '';
  }
  if (/^[\\/]+$/.test(trimmed)) {
    return '/';
  }
  if (/^[A-Za-z]:[\\/]+$/.test(trimmed)) {
    return `${trimmed.slice(0, 2)}\\`;
  }
  return trimmed.replace(/[\\/]+$/, '');
}

/** Returns an existing live project whose `root_path` matches any of `candidatePaths`. */
export function findMatchingProjectByPath(
  projects: readonly Project[],
  candidatePaths: readonly string[],
): Project | undefined {
  const normalizedTargets = new Set<string>();
  for (const candidate of candidatePaths) {
    const normalized = normalizeFolderPath(candidate);
    if (normalized.length > 0) {
      normalizedTargets.add(normalized);
    }
  }
  if (normalizedTargets.size === 0) {
    return undefined;
  }
  return projects.find(
    (project) =>
      project.deleted_at_utc_ms == null &&
      normalizedTargets.has(normalizeFolderPath(project.root_path)),
  );
}

function extractInvokeErrorText(err: unknown): string {
  if (typeof err === 'string') {
    return err.trim();
  }
  if (err instanceof Error) {
    return err.message.trim();
  }
  return String(err).trim();
}

/**
 * Opens the native OS folder picker through Tauri's `pick_folder` command (enabling folder
 * creation in Finder/Explorer/Portal). Returns `'fallback'` when outside Tauri or when the
 * OS lacks a native picker tool so callers can open `FolderPickerModal` seamlessly.
 */
export async function pickNativeFolder(
  options?: NativeFolderPickerOptions,
): Promise<NativeFolderPickResult> {
  const invoke = readTauriInvoke();
  if (invoke === null) {
    return { kind: 'fallback' };
  }

  const initialPath = resolveDefaultWorkspaceInitialPath(options?.initialPath);
  const title = options?.title?.trim();
  const args: Record<string, string> = {};
  if (initialPath !== undefined) {
    args['initialPath'] = initialPath;
  }
  if (title !== undefined && title.length > 0) {
    args['title'] = title;
  }

  try {
    const raw = await invoke('pick_folder', args);
    if (raw === null || raw === undefined) {
      return { kind: 'cancelled' };
    }
    if (typeof raw === 'string') {
      const trimmed = raw.trim();
      if (trimmed.length === 0) {
        return { kind: 'cancelled' };
      }
      return { kind: 'picked', path: trimmed };
    }
    return { kind: 'fallback' };
  } catch (err: unknown) {
    const message = extractInvokeErrorText(err);
    if (message === 'picker_busy') {
      return { kind: 'busy' };
    }
    return { kind: 'fallback' };
  }
}
