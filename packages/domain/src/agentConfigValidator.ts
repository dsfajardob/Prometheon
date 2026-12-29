import type {
  AgentConfigFile,
  PluginListEntry,
} from '@prometheon/contracts';
import {
  validateAssetWorker,
  validateDataFields,
} from '@prometheon/contracts';
import { getBundledHarness, listBundledHarnesses } from './bundledHarnesses';
import {
  agentConfigFileToProfile,
  definitionVersionError,
  isSafeDefinitionId,
  parseJsonUnknown,
  scanDefinitionSecrets,
} from './definitionParsers';
import type { ParseAgentConfigResult } from './definitionParsers';
import { parseAgentConfigFile } from './harnessApiClient';

export function parseAndValidateAgentConfigJson(
  rawJson: string,
  tsMs: number = Date.now(),
  installedPlugins?: readonly PluginListEntry[],
): ParseAgentConfigResult {
  const secretHits = scanDefinitionSecrets(rawJson);
  if (secretHits.length > 0) {
    return {
      ok: false,
      errors: [
        `Agent definition must not contain credentials or API key patterns (${secretHits.join(', ')}).`,
      ],
    };
  }

  let parsed: unknown;
  try {
    parsed = parseJsonUnknown(rawJson);
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error
          ? `Invalid JSON in agent definition: ${err.message}`
          : 'Invalid JSON in agent definition.',
      ],
    };
  }

  let config: AgentConfigFile;
  try {
    config = parseAgentConfigFile(parsed, 'AgentConfigFile');
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error ? err.message : 'Invalid AgentConfigFile schema.',
      ],
    };
  }

  const errors: string[] = [];
  if (config.schema_version !== 1) {
    errors.push(
      `Unsupported agent schema_version ${String(config.schema_version)} (expected 1).`,
    );
  }
  const agentVersionError = definitionVersionError(config.definition_version);
  if (agentVersionError !== null) {
    errors.push(agentVersionError);
  }
  if (!isSafeDefinitionId(config.agent_id)) {
    errors.push(
      `Invalid agent_id "${config.agent_id}": must be a non-empty safe identifier without path separators.`,
    );
  }
  if (config.name.trim().length === 0) {
    errors.push('Agent name must not be empty.');
  }
  if (config.role.trim().length === 0) {
    errors.push('Agent role must not be empty.');
  }
  const harnessDef = getBundledHarness(config.provider);
  // An empty model means the CLI's own default, for a harness that ships no model list.
  if (config.model.trim().length === 0 && (harnessDef?.models.length ?? 1) > 0) {
    errors.push('Agent model must not be empty.');
  }
  if (harnessDef === undefined) {
    const known = listBundledHarnesses()
      .map((item) => item.harness_id)
      .join(', ');
    errors.push(
      `Unknown harness "${config.provider}" (known harnesses: ${known}).`,
    );
  } else if (config.harness_class !== harnessDef.harness_class) {
    errors.push(
      `harness_class "${config.harness_class}" does not match provider "${config.provider}" (expected "${harnessDef.harness_class}").`,
    );
  }

  if (config.budgets.timeout_secs <= 0) {
    errors.push('Agent budgets.timeout_secs must be greater than 0.');
  }
  // The asset settings as the daemon reads and checks them; the CLI's capabilities are not
  // known here, so the Picture way is judged by the daemon only.
  if (config.asset_worker != null) {
    if (config.runtime_kind === 'custom_program') {
      errors.push('asset_worker: A custom program cannot be an asset worker.');
    }
    for (const problem of validateAssetWorker(config.asset_worker, config.tools, config.output_contract, null)) {
      errors.push(`${problem.field.replace(/^runtime\./, '')}: ${problem.message}`);
    }
  }
  // As the daemon refuses it: a custom program runs no CLI, so it cannot answer a session's chat.
  if (config.runtime_kind === 'custom_program' && (config.coordinator_commands?.length ?? 0) > 0) {
    errors.push('A custom program agent cannot declare coordinator_commands.');
  }
  // An imported agent's data fields keep the agent form's rule; data with no field list takes any fields.
  const contract = config.output_contract;
  if (contract.kind === 'data' && contract.fields != null) {
    for (const [field, why] of Object.entries(validateDataFields(contract.fields))) errors.push(`${field}: ${why}`);
  }

  if (errors.length > 0) {
    return { ok: false, errors };
  }

  return {
    ok: true,
    config,
    profile: agentConfigFileToProfile(config, tsMs, installedPlugins),
  };
}
