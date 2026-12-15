import type {
  AgentProfile,
  FlowGraph,
  SessionTemplateDocument,
} from '@prometheon/contracts';
import { defaultDefinitionRegistry } from '@prometheon/domain';
import type {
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

function hasDaemonClient(daemonClient: DaemonClientRef): boolean {
  return daemonClient !== null && daemonClient !== undefined;
}

/**
 * Offline bundle fallback used only when no daemon client exists (the offline
 * web build and standalone UI tests). Callers pass the daemon client reference
 * itself rather than a boolean so live screens cannot accidentally bypass the
 * daemon.
 */
export function getOfflineBundledAgents(
  daemonClient: DaemonClientRef,
): readonly AgentProfile[] {
  return hasDaemonClient(daemonClient)
    ? []
    : defaultDefinitionRegistry.listAgents();
}

export function getOfflineBundledFlowTemplates(
  daemonClient: DaemonClientRef,
): readonly FlowGraph[] {
  return hasDaemonClient(daemonClient)
    ? []
    : defaultDefinitionRegistry.listFlowTemplates();
}

export function getOfflineBundledFlows(
  daemonClient: DaemonClientRef,
): readonly FlowGraph[] {
  return hasDaemonClient(daemonClient)
    ? []
    : [
        ...defaultDefinitionRegistry.listFlowTemplates(),
        ...defaultDefinitionRegistry.listCreatedFlows(),
      ];
}

export function getOfflineBundledSessionTemplates(
  daemonClient: DaemonClientRef,
): readonly SessionTemplateDocument[] {
  return hasDaemonClient(daemonClient)
    ? []
    : defaultDefinitionRegistry.listSessionTemplates();
}
