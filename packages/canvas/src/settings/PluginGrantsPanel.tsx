import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginGrantSetting, PluginGrantsView, PluginHostGrant, ProjectId } from '@prometheon/contracts';
import type { PluginsApiClient } from '@prometheon/domain';
import { Badge, NativeSelect, announce, part, useI18n } from '@prometheon/ui';
import type { MessageKey, NativeSelectOption } from '@prometheon/ui';
import { pluginErrorSentence } from './pluginErrorWords';

type ProjectGrantChoice = 'inherit' | 'allow' | 'deny';

const GRANT_COPY: Readonly<Record<PluginHostGrant, { readonly label: MessageKey; readonly summary: MessageKey; readonly cost: MessageKey }>> = {
  'runs.start': {
    label: 'pluginGrants.grant.runs.start.label',
    summary: 'pluginGrants.grant.runs.start.summary',
    cost: 'pluginGrants.grant.runs.start.cost',
  },
  'records.read': {
    label: 'pluginGrants.grant.records.read.label',
    summary: 'pluginGrants.grant.records.read.summary',
    cost: 'pluginGrants.grant.records.read.cost',
  },
  'definitions.propose': {
    label: 'pluginGrants.grant.definitions.propose.label',
    summary: 'pluginGrants.grant.definitions.propose.summary',
    cost: 'pluginGrants.grant.definitions.propose.cost',
  },
};

/** The saved answer for `grant` in one scope's list, or `null` when that scope leaves it undecided. */
export function findGrantAnswer(list: readonly PluginGrantSetting[] | null | undefined, grant: PluginHostGrant): boolean | null {
  return list?.find((item) => item.grant === grant)?.allowed ?? null;
}

/** Replaces `grant` in the app-scope list: allowing sets `allowed: true`; taking back drops it. */
export function replaceAppGrant(current: readonly PluginGrantSetting[], grant: PluginHostGrant, allowed: boolean): PluginGrantSetting[] {
  const rest = current.filter((item) => item.grant !== grant);
  return allowed ? [...rest, { grant, allowed: true }] : rest;
}

/** Replaces `grant` in the project-scope list: `inherit` drops it so the project follows the app. */
export function replaceProjectGrant(current: readonly PluginGrantSetting[], grant: PluginHostGrant, choice: ProjectGrantChoice): PluginGrantSetting[] {
  const rest = current.filter((item) => item.grant !== grant);
  if (choice === 'inherit') return rest;
  return [...rest, { grant, allowed: choice === 'allow' }];
}

/** Whether a grant update took `runs.start` back (either for the open project or for the whole app). */
export function didRevokeRunsStart(prev: PluginGrantsView, next: PluginGrantsView, scope: 'app' | 'project'): boolean {
  const prevEffective = prev.effective.includes('runs.start');
  const nextEffective = next.effective.includes('runs.start');
  if (prevEffective && !nextEffective) return true;
  if (scope === 'app') {
    const prevApp = findGrantAnswer(prev.app, 'runs.start') === true;
    const nextApp = findGrantAnswer(next.app, 'runs.start') === true;
    return prevApp && !nextApp;
  }
  return false;
}

export interface PluginGrantsPanelProps {
  readonly pluginId: string;
  readonly initial: PluginGrantsView;
  readonly activeProject: { readonly id: ProjectId; readonly name: string } | null;
  readonly client: PluginsApiClient;
  readonly onChanged: () => Promise<void>;
  readonly onError: (message: string | null) => void;
}

/**
 * Per-plugin host grant answers for the whole app and the open project. A project's answer wins
 * over the app's either way; taking `runs.start` back tells the user that open batches stop after
 * the run that is going.
 */
export function PluginGrantsPanel(props: PluginGrantsPanelProps): ReactElement {
  const { pluginId, initial, activeProject, client, onChanged, onError } = props;
  const { t } = useI18n();
  const [view, setView] = useState<PluginGrantsView>(initial);
  const [saving, setSaving] = useState<PluginHostGrant | null>(null);
  const [runsRevoked, setRunsRevoked] = useState<boolean>(false);
  const activeProjectId = activeProject?.id ?? null;
  const loadedProjectId = useRef<ProjectId | null>(activeProjectId);
  const requestSeq = useRef<number>(0);

  useEffect((): void => {
    if (loadedProjectId.current === activeProjectId) return;
    loadedProjectId.current = activeProjectId;
    const seq = ++requestSeq.current;
    void client.getGrants(pluginId, activeProjectId ?? undefined).then((fresh) => {
      if (seq === requestSeq.current) setView(fresh);
    }).catch((err: unknown) => {
      if (seq === requestSeq.current) onError(pluginErrorSentence(err));
    });
  }, [activeProjectId, client, onError, pluginId]);

  const updateAppGrant = async (grant: PluginHostGrant, allowed: boolean): Promise<void> => {
    if (saving !== null) return;
    const seq = ++requestSeq.current;
    const prev = view;
    setSaving(grant);
    onError(null);
    try {
      const written = await client.setGrants(pluginId, { scope: { kind: 'app' }, grants: replaceAppGrant(prev.app ?? [], grant, allowed) });
      // `PUT` at app scope answers without a project's overrides: re-read for the open project so its effective state stays exact.
      const next = activeProjectId !== null ? await client.getGrants(pluginId, activeProjectId) : written;
      if (seq !== requestSeq.current) return;
      setView(next);
      if (grant === 'runs.start') {
        const revoked = didRevokeRunsStart(prev, next, 'app');
        setRunsRevoked(revoked);
        if (revoked) announce(t('pluginGrants.runsRevoked'));
      }
      await onChanged();
    } catch (err: unknown) {
      if (seq === requestSeq.current) onError(pluginErrorSentence(err));
    } finally {
      if (seq === requestSeq.current) setSaving(null);
    }
  };

  const updateProjectGrant = async (grant: PluginHostGrant, choice: ProjectGrantChoice): Promise<void> => {
    if (saving !== null || activeProjectId === null) return;
    const seq = ++requestSeq.current;
    const prev = view;
    setSaving(grant);
    onError(null);
    try {
      const next = await client.setGrants(pluginId, {
        scope: { kind: 'project', project_id: activeProjectId },
        grants: replaceProjectGrant(prev.project ?? [], grant, choice),
      });
      if (seq !== requestSeq.current) return;
      setView(next);
      if (grant === 'runs.start') {
        const revoked = didRevokeRunsStart(prev, next, 'project');
        setRunsRevoked(revoked);
        if (revoked) announce(t('pluginGrants.runsRevoked'));
      }
      await onChanged();
    } catch (err: unknown) {
      if (seq === requestSeq.current) onError(pluginErrorSentence(err));
    } finally {
      if (seq === requestSeq.current) setSaving(null);
    }
  };

  if (view.requested.length === 0) {
    return <p className="text-xs text-muted-foreground" data-testid="plugin-grants-empty">{t('pluginGrants.empty')}</p>;
  }

  return (
    <div className="space-y-3" data-testid="plugin-grants-panel">
      <p className="text-xs text-muted-foreground">{t('pluginGrants.intro')}</p>
      {runsRevoked ? (
        <p {...part('well')} role="status" data-testid="plugin-grants-runs-revoked" className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-foreground">
          {t('pluginGrants.runsRevoked')}
        </p>
      ) : null}
      <ul className="space-y-3">
        {view.requested.map((grant) => {
          const copy = GRANT_COPY[grant];
          const label = t(copy.label);
          const appAllowed = findGrantAnswer(view.app, grant) === true;
          const projectAnswer = findGrantAnswer(view.project, grant);
          const projectChoice: ProjectGrantChoice = projectAnswer === null ? 'inherit' : projectAnswer ? 'allow' : 'deny';
          const effective = view.effective.includes(grant);
          const appOptions: readonly NativeSelectOption[] = [
            { value: 'not_allowed', label: t('pluginGrants.notAllowed') },
            { value: 'allowed', label: t('pluginGrants.allowed') },
          ];
          const projectOptions: readonly NativeSelectOption[] = activeProject === null ? [] : [
            { value: 'inherit', label: t(appAllowed ? 'pluginGrants.followAppAllowed' : 'pluginGrants.followAppNotAllowed') },
            { value: 'allow', label: t('pluginGrants.allowInProject', { project: activeProject.name }) },
            { value: 'deny', label: t('pluginGrants.denyInProject', { project: activeProject.name }) },
          ];
          const effectiveLabel = activeProject !== null
            ? t(effective ? 'pluginGrants.allowedInProject' : 'pluginGrants.notAllowedInProject', { project: activeProject.name })
            : t(effective ? 'pluginGrants.allowed' : 'pluginGrants.notAllowed');
          return (
            <li {...part('card')} key={grant} data-testid={`plugin-grant-row-${grant}`} className="space-y-2 rounded-md border border-border bg-card p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0 flex-1">
                  <p className="text-sm font-medium text-foreground">
                    {label} <span className="font-mono text-xs font-normal text-muted-foreground">{grant}</span>
                  </p>
                  <p className="mt-0.5 text-xs text-muted-foreground">{t(copy.summary)}</p>
                  <p className="mt-0.5 text-xs text-muted-foreground">{t(copy.cost)}</p>
                </div>
                <Badge tone={effective ? 'success' : 'neutral'} testId={`plugin-grant-effective-${grant}`}>{effectiveLabel}</Badge>
              </div>
              <div className="grid grid-cols-1 gap-2 pt-1 sm:grid-cols-2">
                <NativeSelect
                  id={`plugin-grant-app-${pluginId}-${grant}`}
                  label={t('pluginGrants.appLabel')}
                  value={appAllowed ? 'allowed' : 'not_allowed'}
                  options={appOptions}
                  testId={`plugin-grant-app-${grant}`}
                  disabled={saving !== null}
                  onChange={(val): void => { void updateAppGrant(grant, val === 'allowed'); }}
                />
                {activeProject !== null ? (
                  <NativeSelect
                    id={`plugin-grant-project-${pluginId}-${grant}`}
                    label={t('pluginGrants.projectLabel', { project: activeProject.name })}
                    value={projectChoice}
                    options={projectOptions}
                    testId={`plugin-grant-project-${grant}`}
                    disabled={saving !== null}
                    onChange={(val): void => {
                      const next: ProjectGrantChoice = val === 'allow' || val === 'deny' ? val : 'inherit';
                      void updateProjectGrant(grant, next);
                    }}
                  />
                ) : null}
              </div>
            </li>
          );
        })}
      </ul>
      {activeProject === null ? (
        <p className="text-xs text-muted-foreground" data-testid="plugin-grants-no-project">{t('pluginGrants.noOpenProject')}</p>
      ) : null}
    </div>
  );
}
