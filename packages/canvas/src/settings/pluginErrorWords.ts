import { PluginsApiError } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';

const messageOf = (err: unknown): string => (err instanceof Error ? err.message : String(err));

/** One sentence for a refused plugin change, in the chosen language: the 409 codes in words, else the daemon's detail as given. */
export function pluginErrorSentence(err: unknown): string {
  const locale = getLocale();
  const refusal = err instanceof PluginsApiError ? err.refusal : null;
  if (refusal?.code === 'run_in_progress') return translate(locale, 'pluginError.runInProgress');
  if (refusal?.code === 'plugin_uninstalling') return translate(locale, 'pluginError.uninstalling');
  if (refusal?.code === 'notice_not_confirmed') return translate(locale, 'pluginError.noticeNotConfirmed');
  if (refusal?.code === 'grant_not_requested') return translate(locale, 'pluginError.grantNotRequested', { grant: refusal.grant });
  if (refusal?.code === 'in_use') {
    const templates = (refusal.session_templates ?? []).map((name) => translate(locale, 'pluginError.sessionTemplate', { name }));
    const users = [
      ...refusal.agents.map((name) => translate(locale, 'pluginError.agent', { name })),
      ...refusal.flows.map((name) => translate(locale, 'pluginError.flow', { name })),
      ...templates,
    ];
    if (users.length > 0) return translate(locale, 'pluginError.inUse', { users: users.join(', ') });
  }
  return messageOf(err);
}
