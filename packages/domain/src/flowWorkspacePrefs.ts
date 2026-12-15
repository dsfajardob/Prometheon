import type { FlowId, FlowNode } from '@prometheon/contracts';

export const FLOW_WORKSPACES_STORAGE_KEY: string =
  'prometheon.flowWorkspaces.v1';

const listeners = new Set<() => void>();

function notifyListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

function getStorage(): Storage | null {
  try {
    const storage = globalThis.localStorage;
    if (
      typeof storage === 'object' &&
      storage !== null &&
      typeof storage.getItem === 'function' &&
      typeof storage.setItem === 'function' &&
      typeof storage.removeItem === 'function'
    ) {
      return storage;
    }
    return null;
  } catch {
    return null;
  }
}

function isExplicitAbsolutePath(rawPath: string): boolean {
  const trimmed = rawPath.trim();
  return (
    trimmed.startsWith('/') ||
    trimmed.startsWith('\\\\') ||
    /^[A-Za-z]:[\\/]/.test(trimmed)
  );
}

/** True only when `nodes` has Workspace input(s) and every one names an explicit absolute path. */
export function flowHasExplicitWorkspaceInput(
  nodes: readonly FlowNode[],
): boolean {
  let found = false;
  for (const node of nodes) {
    if (
      'Input' in node.kind &&
      node.kind.Input.value !== 'Skip' &&
      'Workspace' in node.kind.Input.value
    ) {
      found = true;
      if (!isExplicitAbsolutePath(node.kind.Input.value.Workspace.repo_root)) {
        return false;
      }
    }
  }
  return found;
}

function readFlowWorkspaceMap(): Record<string, string> {
  const storage = getStorage();
  if (storage === null) {
    return {};
  }
  try {
    const raw = storage.getItem(FLOW_WORKSPACES_STORAGE_KEY);
    if (raw === null || raw.trim().length === 0) {
      return {};
    }
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
      return {};
    }
    const map: Record<string, string> = {};
    for (const [key, value] of Object.entries(parsed)) {
      if (
        key.trim().length > 0 &&
        typeof value === 'string' &&
        isExplicitAbsolutePath(value)
      ) {
        map[key] = value.trim();
      }
    }
    return map;
  } catch {
    return {};
  }
}

function writeFlowWorkspaceMap(map: Record<string, string>): void {
  const storage = getStorage();
  if (storage === null) {
    return;
  }
  try {
    if (Object.keys(map).length === 0) {
      storage.removeItem(FLOW_WORKSPACES_STORAGE_KEY);
    } else {
      storage.setItem(FLOW_WORKSPACES_STORAGE_KEY, JSON.stringify(map));
    }
  } catch {
    // Ignore storage persistence errors in constrained browser environments.
  }
}

export function getRememberedFlowWorkspace(flowId: FlowId): string | null {
  return readFlowWorkspaceMap()[flowId] ?? null;
}

export function rememberFlowWorkspace(
  flowId: FlowId,
  workspaceRoot: string,
): void {
  const trimmed = workspaceRoot.trim();
  if (flowId.trim().length === 0 || !isExplicitAbsolutePath(trimmed)) {
    return;
  }
  const map = readFlowWorkspaceMap();
  map[flowId] = trimmed;
  writeFlowWorkspaceMap(map);
  notifyListeners();
}

export function forgetFlowWorkspace(flowId: FlowId): void {
  const map = readFlowWorkspaceMap();
  if (flowId in map) {
    delete map[flowId];
    writeFlowWorkspaceMap(map);
    notifyListeners();
  }
}

export function subscribeFlowWorkspacePrefs(
  listener: () => void,
): () => void {
  listeners.add(listener);
  return (): void => {
    listeners.delete(listener);
  };
}
