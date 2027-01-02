import type {
  AgentConfigFileDocument,
  AgentProfile,
  HarnessCapabilities,
  HarnessOverview,
} from '@prometheon/contracts';
import { defaultDefinitionRegistry } from '../definitionRegistry';
import { parseAgentConfigFile } from '../harnessApiClient';

export const EMPTY_HARNESS_CAPABILITIES: HarnessCapabilities = {
  structured_stream: false,
  system_prompt: false,
  resume: false,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

export function makeHarnessOverviewsFromDefinitions(): HarnessOverview[] {
  return defaultDefinitionRegistry.listHarnesses().map((def) => ({
    descriptor: {
      harness_id: def.harness_id,
      harness_class: def.harness_class,
      display_name: def.display_name,
      binary_name: def.binary_name,
      capabilities: EMPTY_HARNESS_CAPABILITIES,
      commands: [
        ...defaultDefinitionRegistry.listHarnessCommands(def.harness_id),
      ],
      models: def.models.map((m) => ({ ...m, efforts: [...m.efforts] })),
      ...(def.default_model !== undefined
        ? { default_model: def.default_model }
        : {}),
      ...(def.install_hint !== undefined
        ? { install_hint: def.install_hint }
        : {}),
      ...(def.checked_versions !== undefined
        ? { checked_versions: def.checked_versions }
        : {}),
    },
    detection: {
      harness_id: def.harness_id,
      installed: true,
      version: '1.0.0',
      resolved_path: `/usr/local/bin/${def.binary_name}`,
      login: 'unknown',
    },
  }));
}

export function makeMockAgentConfigDocument(
  target: AgentProfile,
): AgentConfigFileDocument {
  const exported = defaultDefinitionRegistry.exportAgentJson(target);
  const isClass =
    target.ui_meta?.backing_kind === 'CliHarnessClass' || exported === null;
  const harnessClass = target.ui_meta?.harness_class ?? 'UnknownHarness';
  return {
    agent_id: target.id,
    backing_kind: isClass ? 'CliHarnessClass' : 'ConfigFile',
    harness_class: harnessClass,
    file_path: isClass ? null : `agents/${target.id}.json`,
    config:
      exported !== null ? parseAgentConfigFile(JSON.parse(exported)) : null,
    raw_json:
      exported ??
      JSON.stringify(
        {
          agent_id: target.id,
          backing_kind: 'CliHarnessClass',
          harness_class: harnessClass,
        },
        null,
        2,
      ),
  };
}
