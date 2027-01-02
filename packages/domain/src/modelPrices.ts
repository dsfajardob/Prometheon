import type {
  AgentProfile,
  AgentId,
  HarnessDescriptor,
  HarnessId,
  HarnessModelDef,
  ModelPrice,
  TurnAgentExecution,
} from '@prometheon/contracts';

/**
 * The `price_per_mtok` of a model in the harness descriptors the daemon serves, by harness id
 * and model id. The shipped harness files carry no prices: only a user's harness file sets one.
 */
export type ModelPriceLookup = (harnessId: HarnessId, modelId: string) => ModelPrice | undefined;

/**
 * The price of the model one agent run of a turn used; `undefined` when none is known. A run
 * that names the CLI it ran on (one a fallback moved) is priced there, else on its agent's CLI.
 */
export type RunPriceLookup = (
  run: Pick<TurnAgentExecution, 'agent_id' | 'model_label'> & { readonly harness_id?: HarnessId },
) => ModelPrice | undefined;

export const NO_RUN_PRICES: RunPriceLookup = () => undefined;

export function buildModelPriceLookup(descriptors: readonly HarnessDescriptor[]): ModelPriceLookup {
  const modelsByHarness = new Map<HarnessId, readonly HarnessModelDef[]>(
    descriptors.map((descriptor) => [descriptor.harness_id, descriptor.models]),
  );
  return (harnessId, modelId) => {
    const models = modelsByHarness.get(harnessId) ?? [];
    // A record that carries a model's label rather than its id is matched by label, but only
    // among the models of its own harness: two harnesses may list the same model differently.
    const model = models.find((m) => m.id === modelId) ?? models.find((m) => m.label === modelId);
    return model?.price_per_mtok ?? undefined;
  };
}

/**
 * Prices agent runs: a run names its agent and the model it used, and the agent's file names
 * its harness. A run whose agent is unknown, or not a CLI harness agent, has no price.
 */
export function buildRunPriceLookup(
  descriptors: readonly HarnessDescriptor[],
  agents: readonly AgentProfile[],
): RunPriceLookup {
  const priceOf = buildModelPriceLookup(descriptors);
  const harnessByAgent = new Map<AgentId, HarnessId>();
  for (const agent of agents) {
    if (agent.runtime.runtime_kind === 'cli_harness') {
      harnessByAgent.set(agent.id, agent.runtime.provider);
    }
  }
  return (run) => {
    const harnessId = run.harness_id
      ?? (run.agent_id === null || run.agent_id === undefined ? undefined : harnessByAgent.get(run.agent_id));
    return harnessId === undefined ? undefined : priceOf(harnessId, run.model_label);
  };
}
