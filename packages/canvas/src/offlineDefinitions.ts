import { useEffect, useMemo, useState } from 'react';
import type {
  AgentProfile,
  FlowGraph,
  SessionTemplateDocument,
} from '@prometheon/contracts';
import { loadBundledDefinitions } from '@prometheon/domain';
import type {
  DefinitionRegistry,
  FlowApiClient,
  HarnessConfigApiClient,
  Spec002ApiClient,
  Spec003ApiClient,
} from '@prometheon/domain';

export type DaemonClientRef =
  | FlowApiClient
  | Spec002ApiClient
  | Spec003ApiClient
  | HarnessConfigApiClient
  | null
  | undefined;

const EMPTY_AGENTS: readonly AgentProfile[] = [];
const EMPTY_FLOWS: readonly FlowGraph[] = [];
const EMPTY_SESSION_TEMPLATES: readonly SessionTemplateDocument[] = [];

function hasDaemonClient(daemonClient: DaemonClientRef): boolean {
  return daemonClient !== null && daemonClient !== undefined;
}

let cachedRegistry: DefinitionRegistry | null = null;
let inFlightRegistry: Promise<DefinitionRegistry> | null = null;

function loadCachedRegistry(): Promise<DefinitionRegistry> {
  if (cachedRegistry !== null) {
    return Promise.resolve(cachedRegistry);
  }
  if (inFlightRegistry === null) {
    inFlightRegistry = loadBundledDefinitions()
      .then((registry) => {
        cachedRegistry = registry;
        return registry;
      })
      .catch((err: unknown) => {
        inFlightRegistry = null;
        throw err;
      });
  }
  return inFlightRegistry;
}

function useOfflineRegistry(
  daemonClient: DaemonClientRef,
  enabled: boolean = true,
): DefinitionRegistry | null {
  const needsOffline = enabled && !hasDaemonClient(daemonClient);
  const [registry, setRegistry] = useState<DefinitionRegistry | null>(() =>
    needsOffline ? cachedRegistry : null,
  );

  useEffect((): (() => void) | undefined => {
    if (!needsOffline || cachedRegistry !== null) {
      return undefined;
    }
    let cancelled = false;
    void loadCachedRegistry()
      .then((loaded) => {
        if (!cancelled) {
          setRegistry(loaded);
        }
      })
      .catch((): void => {
        // Offline bundle chunk failed to load; keep empty fallback rather than rejecting unhandled.
      });
    return (): void => {
      cancelled = true;
    };
  }, [needsOffline]);

  return needsOffline ? (cachedRegistry ?? registry) : null;
}

/**
 * Offline bundle loaders used only when no daemon client exists (the offline
 * web build and standalone UI tests). Callers pass the daemon client reference
 * itself rather than a boolean so live screens cannot accidentally bypass the
 * daemon, and production builds keep `generatedDefinitions.ts` out of the eager entry chunk.
 */
export async function loadOfflineBundledAgents(
  daemonClient: DaemonClientRef,
): Promise<readonly AgentProfile[]> {
  if (hasDaemonClient(daemonClient)) {
    return EMPTY_AGENTS;
  }
  const registry = await loadCachedRegistry();
  return registry.listAgents();
}

export async function loadOfflineBundledFlowTemplates(
  daemonClient: DaemonClientRef,
): Promise<readonly FlowGraph[]> {
  if (hasDaemonClient(daemonClient)) {
    return EMPTY_FLOWS;
  }
  const registry = await loadCachedRegistry();
  return registry.listFlowTemplates();
}

export async function loadOfflineBundledFlows(
  daemonClient: DaemonClientRef,
): Promise<readonly FlowGraph[]> {
  if (hasDaemonClient(daemonClient)) {
    return EMPTY_FLOWS;
  }
  const registry = await loadCachedRegistry();
  return [...registry.listFlowTemplates(), ...registry.listCreatedFlows()];
}

export async function loadOfflineBundledSessionTemplates(
  daemonClient: DaemonClientRef,
): Promise<readonly SessionTemplateDocument[]> {
  if (hasDaemonClient(daemonClient)) {
    return EMPTY_SESSION_TEMPLATES;
  }
  const registry = await loadCachedRegistry();
  return registry.listSessionTemplates();
}

export function getCachedOfflineBundledSessionTemplates(
  daemonClient: DaemonClientRef,
): readonly SessionTemplateDocument[] {
  if (hasDaemonClient(daemonClient) || cachedRegistry === null) {
    return EMPTY_SESSION_TEMPLATES;
  }
  return cachedRegistry.listSessionTemplates();
}

export function useOfflineBundledAgents(
  daemonClient: DaemonClientRef,
  enabled: boolean = true,
): readonly AgentProfile[] {
  const registry = useOfflineRegistry(daemonClient, enabled);
  return useMemo<readonly AgentProfile[]>(
    () => (registry === null ? EMPTY_AGENTS : registry.listAgents()),
    [registry],
  );
}

export function useOfflineBundledFlowTemplates(
  daemonClient: DaemonClientRef,
  enabled: boolean = true,
): readonly FlowGraph[] {
  const registry = useOfflineRegistry(daemonClient, enabled);
  return useMemo<readonly FlowGraph[]>(
    () => (registry === null ? EMPTY_FLOWS : registry.listFlowTemplates()),
    [registry],
  );
}

export function useOfflineBundledFlows(
  daemonClient: DaemonClientRef,
  enabled: boolean = true,
): readonly FlowGraph[] {
  const registry = useOfflineRegistry(daemonClient, enabled);
  return useMemo<readonly FlowGraph[]>(
    () =>
      registry === null
        ? EMPTY_FLOWS
        : [...registry.listFlowTemplates(), ...registry.listCreatedFlows()],
    [registry],
  );
}
