import type { FlowId, ProjectId } from '@prometheon/contracts';

/** What the New session form remembers in this browser: UI preferences only, never work. */
export const NEW_SESSION_MEMORY_KEY = 'prometheon.newSession.v1';

export interface NewSessionMemory {
  /** Whether More options was left open. */
  readonly moreOptionsOpen: boolean;
  /** The project the last session was started in. */
  readonly lastProjectId: ProjectId | null;
  /** The flow the last session of each project was started with; a template start removes the entry. */
  readonly lastFlowByProject: Readonly<Record<ProjectId, FlowId>>;
}

const EMPTY_MEMORY: NewSessionMemory = { moreOptionsOpen: false, lastProjectId: null, lastFlowByProject: {} };

/** Reads stored memory field by field: a missing or wrong field keeps its default. */
export function parseNewSessionMemory(raw: string | null): NewSessionMemory {
  if (raw === null) return EMPTY_MEMORY;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return EMPTY_MEMORY;
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) return EMPTY_MEMORY;
  const record: Readonly<Record<string, unknown>> = Object.fromEntries(Object.entries(parsed));
  const flows = record['lastFlowByProject'];
  const lastFlowByProject: Record<ProjectId, FlowId> = {};
  if (typeof flows === 'object' && flows !== null && !Array.isArray(flows)) {
    for (const [projectId, flowId] of Object.entries(flows)) {
      if (projectId.length > 0 && typeof flowId === 'string' && flowId.length > 0) lastFlowByProject[projectId] = flowId;
    }
  }
  const lastProject = record['lastProjectId'];
  return {
    moreOptionsOpen: record['moreOptionsOpen'] === true,
    lastProjectId: typeof lastProject === 'string' && lastProject.length > 0 ? lastProject : null,
    lastFlowByProject,
  };
}

function storage(): Storage | null {
  try {
    return typeof window === 'undefined' ? null : window.localStorage;
  } catch {
    return null;
  }
}

export function readNewSessionMemory(): NewSessionMemory {
  try {
    return parseNewSessionMemory(storage()?.getItem(NEW_SESSION_MEMORY_KEY) ?? null);
  } catch {
    return EMPTY_MEMORY;
  }
}

function writeNewSessionMemory(update: (prev: NewSessionMemory) => NewSessionMemory): void {
  try {
    storage()?.setItem(NEW_SESSION_MEMORY_KEY, JSON.stringify(update(readNewSessionMemory())));
  } catch {
    // A full or blocked storage only costs the memory, never the form.
  }
}

export function rememberMoreOptionsOpen(open: boolean): void {
  writeNewSessionMemory((prev) => ({ ...prev, moreOptionsOpen: open }));
}

/** Remembers a started session's project, and its flow for that project (none for a template start). */
export function rememberSessionStart(projectId: ProjectId, flowId: FlowId | null): void {
  writeNewSessionMemory((prev) => {
    const { [projectId]: _previous, ...others } = prev.lastFlowByProject;
    return { ...prev, lastProjectId: projectId, lastFlowByProject: flowId !== null ? { ...others, [projectId]: flowId } : others };
  });
}

/** The flow last used in `projectId`, only while that flow is still one of `knownFlowIds`. */
export function rememberedFlowFor(
  memory: NewSessionMemory,
  projectId: string,
  knownFlowIds: ReadonlySet<string>,
): FlowId | null {
  const flowId = projectId.length > 0 ? memory.lastFlowByProject[projectId] : undefined;
  return flowId !== undefined && knownFlowIds.has(flowId) ? flowId : null;
}
