import type { FlowId, ProjectId } from '@prometheon/contracts';

/** The sidebar's preferences, kept per browser. */
export const SIDEBAR_PREFS_STORAGE_KEY: string = 'prometheon.sidebar.v1';
export const SIDEBAR_WIDTH_MIN_PX = 200;
export const SIDEBAR_WIDTH_MAX_PX = 360;

/** The lists past the sidebar with their own Show archived. */
export type ArchivedList = 'sessions' | 'flows' | 'agents';
const ARCHIVED_LISTS: readonly ArchivedList[] = ['sessions', 'flows', 'agents'];

export interface SidebarPrefs {
  readonly collapsed: boolean;
  readonly sidebarWidthPx: number;
  readonly pinnedProjectIds: readonly ProjectId[];
  readonly pinnedFlowIds: readonly FlowId[];
  readonly expandedProjectIds: readonly ProjectId[];
  /** The sidebar's own Show archived, for its projects and flows. */
  readonly showArchived: boolean;
  /** The other lists whose Show archived is on. */
  readonly archivedShownIn: readonly ArchivedList[];
}

export const DEFAULT_SIDEBAR_PREFS: SidebarPrefs = {
  collapsed: false,
  sidebarWidthPx: 240,
  pinnedProjectIds: [],
  pinnedFlowIds: [],
  expandedProjectIds: [],
  showArchived: false,
  archivedShownIn: [],
};

/** A width the sidebar can take: rounded and held within 200-360 px. */
export function clampSidebarWidth(px: number): number {
  if (!Number.isFinite(px)) return DEFAULT_SIDEBAR_PREFS.sidebarWidthPx;
  return Math.min(SIDEBAR_WIDTH_MAX_PX, Math.max(SIDEBAR_WIDTH_MIN_PX, Math.round(px)));
}

function idList(value: unknown, fallback: readonly string[]): readonly string[] {
  if (!Array.isArray(value)) return fallback;
  const ids: string[] = [];
  for (const item of value) {
    if (typeof item === 'string' && item.length > 0 && !ids.includes(item)) ids.push(item);
  }
  return ids;
}

/** Reads stored preferences field by field: a missing or wrong field keeps its default. */
export function parseSidebarPrefs(raw: string | null): SidebarPrefs {
  const d = DEFAULT_SIDEBAR_PREFS;
  if (raw === null) return d;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return d;
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) return d;
  const record: Readonly<Record<string, unknown>> = Object.fromEntries(Object.entries(parsed));
  const width = record['sidebarWidthPx'];
  return {
    collapsed: typeof record['collapsed'] === 'boolean' ? record['collapsed'] : d.collapsed,
    sidebarWidthPx: typeof width === 'number' ? clampSidebarWidth(width) : d.sidebarWidthPx,
    pinnedProjectIds: idList(record['pinnedProjectIds'], d.pinnedProjectIds),
    pinnedFlowIds: idList(record['pinnedFlowIds'], d.pinnedFlowIds),
    expandedProjectIds: idList(record['expandedProjectIds'], d.expandedProjectIds),
    showArchived: typeof record['showArchived'] === 'boolean' ? record['showArchived'] : d.showArchived,
    archivedShownIn: ARCHIVED_LISTS.filter((list) => idList(record['archivedShownIn'], []).includes(list)),
  };
}

export function readSidebarPrefs(storage: Storage | null): SidebarPrefs {
  if (storage === null) return DEFAULT_SIDEBAR_PREFS;
  try {
    return parseSidebarPrefs(storage.getItem(SIDEBAR_PREFS_STORAGE_KEY));
  } catch {
    return DEFAULT_SIDEBAR_PREFS;
  }
}

export function writeSidebarPrefs(storage: Storage | null, prefs: SidebarPrefs): void {
  if (storage === null) return;
  try {
    storage.setItem(SIDEBAR_PREFS_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // A browser that refuses storage keeps the preferences for this visit only.
  }
}

/** `ids` with `id` added at the end, or removed when it is there. */
export function toggleId<T extends string>(ids: readonly T[], id: T): readonly T[] {
  return ids.includes(id) ? ids.filter((other) => other !== id) : [...ids, id];
}

/** Pinned items first, each group keeping the order it came in. */
export function sortPinnedFirst<T>(
  items: readonly T[],
  pinnedIds: readonly string[],
  idOf: (item: T) => string,
): readonly T[] {
  const pinned = new Set(pinnedIds);
  return [...items.filter((item) => pinned.has(idOf(item))), ...items.filter((item) => !pinned.has(idOf(item)))];
}
