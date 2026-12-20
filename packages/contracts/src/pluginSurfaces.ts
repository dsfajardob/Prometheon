// ── Plugin surfaces ─────────────────────────────────────────────────────────────────────
// D-071: a plugin's UI is either a surface it declares as data (`contributes.surfaces`) that the
// host draws, or a module compiled into the app (`packages/canvas/src/plugins/<ui_module>/`)
// that the manifest names by `ui_module`. Nothing is loaded at run time: no iframe, no remote
// module, no script or dynamic import from a plugin folder or URL. An unknown `ui_module` falls
// back to the declared surfaces.

import type { ComponentType } from 'react';
import type {
  AgentId,
  EffectivePlugin,
  NodeId,
  PluginId,
  PluginListEntry,
  PluginSessionView,
  PluginSlot,
  PluginSurfaceDef,
  PluginToolResult,
  PluginTraceStep,
  PluginViewData,
  SessionId,
  Value,
} from './bindings';

/** The place a surface is drawn in; each slot belongs to exactly one kind of place. */
export type PluginSurfaceScope =
  | { readonly kind: 'app' }
  | { readonly kind: 'project'; readonly workspace: string }
  | {
      readonly kind: 'session';
      readonly workspace: string;
      readonly sessionId: SessionId;
      readonly view: PluginSessionView;
      readonly turnId?: string | undefined;
      readonly runId?: string | undefined;
    }
  | { readonly kind: 'inspector'; readonly workspace: string; readonly nodeId: NodeId; readonly runId?: string | undefined }
  | { readonly kind: 'agent'; readonly workspace: string | null; readonly agentId: AgentId };

/**
 * What a surface may ask of the host, bound by the canvas to one plugin and one scope. Every
 * function is injected: none fetches by itself, so `nodes`, `ui` and `inspectors` never reach
 * the domain package (HC6).
 */
export interface PluginHostApi {
  /** Reads a surface's data file. A read only: it never starts the plugin. */
  readonly loadData: (surface: PluginSurfaceDef) => Promise<PluginViewData>;
  /** Reads a declared JSON data file (relative to plugin data dir); `null` when absent (404). */
  readonly loadJson?: ((relPath: string) => Promise<Value | null>) | undefined;
  /** Bumps when a project run finishes so compiled plugin panels can refresh read-only data. */
  readonly refreshTick?: number | undefined;
  /** Runs a declared action on an explicit click; bounded and recorded by the host (D-078). */
  readonly runAction: (actionId: string, args: Value) => Promise<PluginToolResult>;
  /** Reads the plugin's trace for this scope (`inspector_trace`). */
  readonly loadTraces: () => Promise<readonly PluginTraceStep[]>;
  /** Moves to another surface of the same plugin, by `PluginSurfaceDef::id`. */
  readonly openSurface: (surfaceId: string) => void;
}

export interface PluginSurfaceProps {
  readonly pluginId: PluginId;
  readonly surface: PluginSurfaceDef;
  readonly scope: PluginSurfaceScope;
  readonly host: PluginHostApi;
}

/** A first-party screen module compiled into the app. */
export interface PluginUiModule {
  /** Its own components, keyed by surface id; a surface without one is drawn from its data. */
  readonly components: Readonly<Record<string, ComponentType<PluginSurfaceProps>>>;
}

export interface PluginUiPlugin {
  /** The manifest's `ui_module` this module is for. */
  readonly uiModule: string;
  /**
   * Loads the compiled module. Each call starts a new load: the caller keeps the promise per
   * plugin and never calls this during render.
   */
  readonly load: () => Promise<PluginUiModule>;
}

/** One plugin as the selector reads it. */
export interface PluginSurfaceSource {
  readonly entry: PluginListEntry;
  /**
   * The plugin with every layer applied for the scope being drawn. Left out, the list's
   * app-wide `state` decides.
   */
  readonly effective?: EffectivePlugin | undefined;
}

export interface SelectedPluginSurface {
  readonly entry: PluginListEntry;
  readonly surface: PluginSurfaceDef;
}

const SLOT_SCOPE: Readonly<Record<PluginSlot, PluginSurfaceScope['kind']>> = {
  app_page: 'app',
  project_section: 'project',
  session_view_section: 'session',
  inspector_panel: 'inspector',
  agent_section: 'agent',
};

/**
 * Fails closed: a plugin awaiting approval or incompatible is never on. In the app scope its
 * app-wide state decides; in any narrower scope (a project, session, inspector or agent can turn
 * a plugin off) only the daemon's resolution for that scope (`effective`) can turn it on.
 */
function isOn(source: PluginSurfaceSource, scope: PluginSurfaceScope): boolean {
  const { state } = source.entry;
  if (state === 'needs_approval' || state === 'incompatible') {
    return false;
  }
  if (scope.kind === 'app') {
    return source.effective?.enabled ?? state === 'on';
  }
  return source.effective?.enabled === true;
}

/**
 * The surfaces to draw in one slot of one scope: only plugins that are on there, ordered by
 * plugin id and then as the manifest declares them. Empty when there are none.
 */
export function selectPluginSurfaces(
  plugins: readonly PluginSurfaceSource[],
  slot: PluginSlot,
  scope: PluginSurfaceScope,
): readonly SelectedPluginSurface[] {
  if (SLOT_SCOPE[slot] !== scope.kind) {
    return [];
  }
  return plugins
    .filter((source) => isOn(source, scope))
    .map((source) => source.entry)
    .sort((a, b) => {
      const left = a.manifest.plugin_id;
      const right = b.manifest.plugin_id;
      return left < right ? -1 : left > right ? 1 : 0;
    })
    .flatMap((entry) =>
      (entry.manifest.contributes?.surfaces ?? [])
        .filter(
          (surface) =>
            surface.slot === slot &&
            (scope.kind !== 'session' || surface.session_view === scope.view),
        )
        .map((surface) => ({ entry, surface })),
    );
}
