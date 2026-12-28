import type { ReactElement } from 'react';
import type { PluginIncompatibility, PluginTrustReview as TrustReview } from '@prometheon/contracts';
import { translate, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';

/**
 * Why a plugin cannot be installed, in one sentence in `locale`. Ids, versions and the read error
 * are the manifest's and the system's own text, so they stay as written.
 */
export function incompatibleSentence(reason: PluginIncompatibility, locale: Locale): string {
  const say = (key: MessageKey, params?: Readonly<Record<string, string>>): string => translate(locale, key, params);
  switch (reason.reason) {
    case 'unsupported_schema_version': return say('pluginTrust.incompatible.schema', { version: String(reason.schema_version) });
    case 'host_api_out_of_range': return say('pluginTrust.incompatible.hostApi', { min: String(reason.min), max: String(reason.max), host: String(reason.host) });
    case 'unknown_host_module': return say('pluginTrust.incompatible.unknownModule', { module: reason.host_module });
    case 'unknown_capability': return say('pluginTrust.incompatible.unknownCapability', { capability: reason.capability });
    case 'package_unreadable': return say('pluginTrust.incompatible.unreadable', { detail: reason.detail });
    case 'host_module_taken': return say('pluginTrust.incompatible.moduleTaken', { plugin: reason.plugin_id, module: reason.host_module });
    default: return reason satisfies never;
  }
}

const HOST_LISTENER_PREFIX = 'host_listener:->';

/**
 * Each thing the review lists as a plain sentence with its values; `added` leaves out what it does
 * not ask for. The sentences are what the person approves, so each language says exactly the same.
 */
function sentencesOf(r: TrustReview, added: boolean, unprotected: readonly string[], locale: Locale): [MessageKey, readonly string[]][] {
  const one = (v: string | null | undefined): string[] => (v == null ? [] : [v]);
  const allTools = r.tools ?? [];
  const listenerTools = allTools
    .filter((entry) => entry.startsWith(HOST_LISTENER_PREFIX))
    .map((entry) => entry.slice(HOST_LISTENER_PREFIX.length) || entry);
  const actionTools = allTools.filter((entry) => !entry.startsWith(HOST_LISTENER_PREFIX));
  const rows: [MessageKey, readonly string[]][] = [
    ['pluginTrust.runs', r.runs],
    ['pluginTrust.scriptFiles', r.script_files],
    ['pluginTrust.hostModule', one(r.host_module)],
    ['pluginTrust.uiModule', one(r.ui_module)],
    ['pluginTrust.offers', (r.capabilities ?? []).map((c) => translate(locale, `pluginTrust.capability.${c}`))],
    ['pluginTrust.tools', actionTools],
    ['pluginTrust.hostListener', listenerTools],
    ['pluginTrust.definitionFiles', r.definition_files ?? []],
    ['pluginTrust.skillFile', one(r.skill_file)],
    ['pluginTrust.dataGlobs', r.data_globs ?? []],
    ['pluginTrust.readsEnv', r.reads_env],
    ['pluginTrust.writes', r.writes],
    ['pluginTrust.networkHosts', r.network_hosts],
    ['pluginTrust.usesGrants', r.uses_grants],
    ['pluginTrust.permissionSettings', (r.permission_settings ?? []).map((p) => `${p.label} = ${p.value}`)],
    ['pluginTrust.unprotected', unprotected],
  ];
  const listed = rows.filter(([, v]) => v.length > 0);
  if (r.spends_quota) return [...listed, ['pluginTrust.spendsQuota', []]];
  return added ? listed : [...listed, ['pluginTrust.noQuota', []]];
}

/**
 * What a plugin can do, in plain sentences; manifest text is rendered as text only. `unprotected`
 * names approved permission settings an update drops, which widens it without adding anything.
 */
export function PluginTrustReview(props: { readonly review: TrustReview; readonly added?: boolean; readonly unprotected?: readonly string[] }): ReactElement {
  const { locale, t } = useI18n();
  const rows = sentencesOf(props.review, props.added === true, props.unprotected ?? [], locale);
  return (
    <ul className="space-y-1.5 text-xs text-foreground" data-testid="plugin-asks">
      {rows.map(([key, values]) => (
        <li key={key}>
          {t(key)}
          {values.length > 0 ? <span className="block font-mono text-muted-foreground">{values.join(', ')}</span> : null}
        </li>
      ))}
    </ul>
  );
}
