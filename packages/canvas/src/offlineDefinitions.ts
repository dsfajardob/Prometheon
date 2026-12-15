import type {
  AgentProfile,
  FlowGraph,
  SessionTemplateDocument,
} from '@prometheon/contracts';
import { defaultDefinitionRegistry } from '@prometheon/domain';

/**
 * Offline bundle fallback used only when no daemon client is attached (the
 * offline web build and standalone UI tests). When a daemon client exists,
 * screens read live data from the daemon/stores and receive empty arrays here.
 */
export function getOfflineBundledAgents(
  hasDaemonClient: boolean,
): readonly AgentProfile[] {
  return hasDaemonClient ? [] : defaultDefinitionRegistry.listAgents();
}

export function getOfflineBundledFlowTemplates(
  hasDaemonClient: boolean,
): readonly FlowGraph[] {
  return hasDaemonClient ? [] : defaultDefinitionRegistry.listFlowTemplates();
}

export function getOfflineBundledFlows(
  hasDaemonClient: boolean,
): readonly FlowGraph[] {
  return hasDaemonClient
    ? []
    : [
        ...defaultDefinitionRegistry.listFlowTemplates(),
        ...defaultDefinitionRegistry.listCreatedFlows(),
      ];
}

export function getOfflineBundledSessionTemplates(
  hasDaemonClient: boolean,
): readonly SessionTemplateDocument[] {
  return hasDaemonClient ? [] : defaultDefinitionRegistry.listSessionTemplates();
}
