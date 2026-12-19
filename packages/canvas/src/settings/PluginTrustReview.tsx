import type { ReactElement } from 'react';
import type { PluginCapabilityKind, PluginIncompatibility, PluginTrustReview as TrustReview } from '@prometheon/contracts';

const CAPABILITY_WORD: Readonly<Record<PluginCapabilityKind, string>> = {
  mcp_tools: 'tools for agents', skill: 'a skill', commands: 'commands', inspector_trace: 'traces in the inspector',
};

/** Why a plugin cannot be installed, in one sentence. */
export function incompatibleSentence(reason: PluginIncompatibility): string {
  switch (reason.reason) {
    case 'unsupported_schema_version': return `It uses manifest version ${String(reason.schema_version)}, which this app does not read.`;
    case 'host_api_out_of_range': return `It needs app interface ${String(reason.min)} to ${String(reason.max)}; this app has ${String(reason.host)}.`;
    case 'unknown_host_module': return `It needs the built-in module ${reason.host_module}, which this app does not have.`;
    case 'unknown_capability': return `It asks for ${reason.capability}, which this app does not know.`;
    case 'package_unreadable': return `Its files cannot be read: ${reason.detail}`;
    case 'host_module_taken': return `The plugin ${reason.plugin_id} already uses the built-in module ${reason.host_module}.`;
    default: return reason satisfies never;
  }
}

/** Each thing the review lists as a plain sentence with its values; `added` leaves out what it does not ask for. */
function sentencesOf(r: TrustReview, added: boolean, unprotected: readonly string[]): [string, readonly string[]][] {
  const one = (v: string | null | undefined): string[] => (v == null ? [] : [v]);
  const rows: [string, readonly string[]][] = [
    ['It runs these commands:', r.runs],
    ['Its folder holds these scripts and programs:', r.script_files],
    ['It uses this module built into the app:', one(r.host_module)],
    ['It shows screens built into the app from:', one(r.ui_module)],
    ['It offers:', (r.capabilities ?? []).map((c) => CAPABILITY_WORD[c])],
    ['Its actions and context providers call these tools:', r.tools ?? []],
    ['It adds these agents, flows and session templates:', r.definition_files ?? []],
    ['It adds a skill from:', one(r.skill_file)],
    ['It reads these data files:', r.data_globs ?? []],
    ['It reads these environment variables (names only, never their values):', r.reads_env],
    ['It writes to:', r.writes],
    ['It says it contacts these hosts:', r.network_hosts],
    ['It uses these app grants:', r.uses_grants],
    ['These permission settings start at their safe value:', (r.permission_settings ?? []).map((p) => `${p.label} = ${p.value}`)],
    ['These settings are no longer protected as permissions:', unprotected],
  ];
  const listed = rows.filter(([, v]) => v.length > 0);
  if (r.spends_quota) return [...listed, ['It starts CLI runs, which spend your CLI quota.', []]];
  return added ? listed : [...listed, ['It does not spend your CLI quota.', []]];
}

/**
 * What a plugin can do, in plain sentences; manifest text is rendered as text only. `unprotected`
 * names approved permission settings an update drops, which widens it without adding anything.
 */
export function PluginTrustReview(props: { readonly review: TrustReview; readonly added?: boolean; readonly unprotected?: readonly string[] }): ReactElement {
  const rows = sentencesOf(props.review, props.added === true, props.unprotected ?? []);
  return (
    <ul className="space-y-1.5 text-xs text-foreground" data-testid="plugin-asks">
      {rows.map(([sentence, values]) => (
        <li key={sentence}>
          {sentence}
          {values.length > 0 ? <span className="block font-mono text-muted-foreground">{values.join(', ')}</span> : null}
        </li>
      ))}
    </ul>
  );
}
