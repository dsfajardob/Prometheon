import type { HarnessId, HarnessOverview } from '@prometheon/contracts';
import { getSupportedEffortsForModel } from './agentHelpers';

/** Which agent form controls the selected CLI can honour. */
export interface AgentControlAvailability {
  readonly effort: boolean;
  readonly resume: boolean;
  readonly mcp: boolean;
}

const ALL_AVAILABLE: AgentControlAvailability = {
  effort: true,
  resume: true,
  mcp: true,
};

/**
 * Decides from the harness's declared capabilities and its model catalog alone, never from
 * which CLI it is. With no harness selected (or an unknown one) nothing is greyed out.
 */
export function resolveAgentControlAvailability(
  harnesses: readonly HarnessOverview[],
  providerId: HarnessId | null,
  modelId: string,
): AgentControlAvailability {
  const harness =
    providerId === null
      ? undefined
      : harnesses.find((entry) => entry.descriptor.harness_id === providerId);
  if (harness === undefined || providerId === null) {
    return ALL_AVAILABLE;
  }
  const caps = harness.descriptor.capabilities;
  const efforts = getSupportedEffortsForModel(harnesses, providerId, modelId);
  return {
    effort: efforts === null || efforts.length > 0,
    resume: caps.resume === true || caps.session_resume === true,
    mcp: caps.mcp === true,
  };
}
