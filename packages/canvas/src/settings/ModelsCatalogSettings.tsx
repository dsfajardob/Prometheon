import { useEffect, useMemo } from 'react';
import type { ReactElement } from 'react';
import { useShallow } from 'zustand/react/shallow';
import type {
  AgentProfile, CatalogEntryProvenance, CatalogRefreshDiff, HarnessOverview, LoginState,
} from '@prometheon/contracts';
import {
  canListModelsFromClis, catalogEntriesForEditor, findRemovedModelWarnings, useCatalogStore,
} from '@prometheon/domain';
import type { CatalogApiClient } from '@prometheon/domain';
import { Badge, Button, Input, part, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey } from '@prometheon/ui';

const PROVENANCE: Record<CatalogEntryProvenance, { readonly label: MessageKey; readonly tone: BadgeTone }> = {
  shipped: { label: 'modelsCatalog.prov.shipped', tone: 'neutral' },
  cli: { label: 'modelsCatalog.prov.cli', tone: 'info' },
  user: { label: 'modelsCatalog.prov.user', tone: 'accent' },
};
const LOGIN: Record<LoginState, { readonly label: MessageKey; readonly tone: BadgeTone }> = {
  signed_in: { label: 'plans.login.signedIn', tone: 'success' },
  signed_out: { label: 'plans.login.signedOut', tone: 'warning' },
  unknown: { label: 'modelsCatalog.loginUnknown', tone: 'neutral' },
};

function DiffPreview(props: { readonly diffs: readonly CatalogRefreshDiff[]; readonly harnesses: readonly HarnessOverview[]; readonly onAccept: () => void; readonly onDiscard: () => void }): ReactElement {
  const { diffs, harnesses, onAccept, onDiscard } = props;
  const { t } = useI18n();
  const rows = diffs.flatMap((diff) => {
    const name = harnesses.find((h) => h.descriptor.harness_id === diff.harness_id)?.descriptor.display_name ?? diff.harness_id ?? '';
    return [
      ...diff.added.map((e) => ({ key: `${name}+${e.model.id}`, text: t('modelsCatalog.added', { name, id: e.model.id }), tone: 'success' as const })),
      ...diff.changed.map((c) => ({ key: `${name}~${c.after.id}`, text: t('modelsCatalog.changed', { name, id: c.after.id }), tone: 'info' as const })),
      ...diff.removed.map((e) => ({ key: `${name}-${e.model.id}`, text: t('modelsCatalog.removed', { name, id: e.model.id }), tone: 'warning' as const })),
    ];
  });
  return (
    <div {...part('card')} data-testid="catalog-diff-preview" className="flex flex-col gap-3 rounded-md border border-border bg-card p-4">
      <p className="text-xs font-medium text-foreground">{rows.length === 0 ? t('modelsCatalog.noChanges') : t('modelsCatalog.changesLead')}</p>
      {rows.length > 0 ? (
        <ul className="flex flex-col gap-1">
          {rows.map((row) => <li key={row.key}><Badge tone={row.tone}>{row.text}</Badge></li>)}
        </ul>
      ) : null}
      <div className="flex gap-2">
        {rows.length > 0 ? <Button type="button" size="sm" variant="primary" testId="catalog-diff-accept" onClick={onAccept}>{t('modelsCatalog.accept')}</Button> : null}
        <Button type="button" size="sm" variant="ghost" testId="catalog-diff-discard" onClick={onDiscard}>{rows.length > 0 ? t('modelsCatalog.discard') : t('ui.common.close')}</Button>
      </div>
    </div>
  );
}

export interface ModelsCatalogSettingsProps {
  readonly harnesses: readonly HarnessOverview[];
  /** Injected by the app shell; without one nothing is fetched. */
  readonly catalogClient?: CatalogApiClient | null | undefined;
  readonly onDirtyChange?: ((dirty: boolean) => void) | undefined;
}

/** Settings > Models: each harness's merged model list, editable labels and a confirmed CLI refresh. */
export function ModelsCatalogSettings(props: ModelsCatalogSettingsProps): ReactElement {
  const { harnesses, onDirtyChange } = props;
  const { t } = useI18n();
  const client = props.catalogClient ?? null;
  const { saved, draft, dirty, error, pendingDiffs } = useCatalogStore(
    useShallow((s) => ({
      saved: s.saved,
      draft: s.draft,
      dirty: s.dirty,
      error: s.error,
      pendingDiffs: s.pendingDiffs,
    })),
  );

  useEffect((): (() => void) | undefined => {
    if (client === null) return undefined;
    const refetch = (): void => { void useCatalogStore.getState().load(client); };
    refetch();
    window.addEventListener('focus', refetch);
    return (): void => { window.removeEventListener('focus', refetch); };
  }, [client]);
  useEffect((): void => { onDirtyChange?.(dirty); }, [dirty, onDirtyChange]);
  const canListModels = useMemo(() => canListModelsFromClis(harnesses), [harnesses]);

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex flex-col gap-1">
          <h2 id="settings-section-models-heading" className="text-sm font-semibold tracking-tight text-foreground">{t('modelsCatalog.title')}</h2>
          <p className="text-xs leading-relaxed text-muted-foreground">{t('modelsCatalog.lead')}</p>
        </div>
        {client !== null ? <div className="flex gap-2">
          {dirty ? <Button type="button" size="sm" variant="ghost" testId="catalog-discard-edits" onClick={(): void => { useCatalogStore.getState().discardEdits(); }}>{t('modelsCatalog.discardEdits')}</Button> : null}
          {dirty
            ? <Button type="button" size="sm" variant="primary" testId="catalog-save" onClick={(): void => { void useCatalogStore.getState().save(client); }}>{t('builder.save')}</Button>
            : canListModels ? <Button type="button" size="sm" variant="secondary" testId="catalog-refresh" onClick={(): void => { void useCatalogStore.getState().previewRefresh(client); }}>{t('modelsCatalog.refresh')}</Button> : null}
        </div> : null}
      </div>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      {pendingDiffs !== null && client !== null ? (
        <DiffPreview diffs={pendingDiffs} harnesses={harnesses} onAccept={(): void => { void useCatalogStore.getState().acceptRefresh(client); }} onDiscard={(): void => { useCatalogStore.getState().discardRefresh(); }} />
      ) : null}
      {harnesses.map(({ descriptor, detection }) => {
        const entries = catalogEntriesForEditor(saved, draft, descriptor);
        const capabilities = Object.entries(descriptor.capabilities).filter(([, on]) => on).map(([name]) => name.replaceAll('_', ' '));
        const login = LOGIN[detection.login];
        return (
          <div key={descriptor.harness_id} data-testid={`catalog-harness-${descriptor.harness_id}`} className="flex flex-col gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-xs font-semibold text-foreground">{descriptor.display_name}</span>
              <Badge tone={login.tone} testId={`catalog-login-${descriptor.harness_id}`}>{t(login.label)}</Badge>
            </div>
            {capabilities.length > 0 ? <p className="text-2xs text-muted-foreground">{capabilities.join(' · ')}</p> : null}
            <ul className="flex flex-col gap-1.5">
              {entries.map(({ model, provenance, removed }) => (
                <li key={model.id} className="flex items-center gap-3">
                  <Input
                    value={model.label} ariaLabel={t('modelsCatalog.labelFor', { id: model.id })} testId={`catalog-label-${model.id}`} className="h-8 max-w-56 text-xs"
                    onChange={(event): void => { useCatalogStore.getState().editModel(descriptor.harness_id, { ...model, label: event.target.value }); }}
                  />
                  <span className="font-mono text-2xs text-muted-foreground">{model.id}</span>
                  <Badge tone={PROVENANCE[provenance].tone} testId={`catalog-provenance-${model.id}`}>{t(PROVENANCE[provenance].label)}</Badge>
                  {model.efforts.length > 0 ? <span className="text-2xs text-muted-foreground">{model.efforts.join(' / ')}</span> : null}
                  {removed === true ? <Badge tone="warning">{t('modelsCatalog.noLongerListed')}</Badge> : null}
                </li>
              ))}
            </ul>
          </div>
        );
      })}
    </div>
  );
}

export interface RemovedModelWarningsProps {
  readonly agents: readonly AgentProfile[];
  readonly catalogClient?: CatalogApiClient | null | undefined;
}

/** Advisory notes for agents whose model a CLI no longer lists. Never changes an agent. */
export function RemovedModelWarnings(props: RemovedModelWarningsProps): ReactElement | null {
  const { catalogClient } = props;
  const { t } = useI18n();
  const saved = useCatalogStore((s) => s.saved);
  // The app shell loads the catalog once; a client given here (tests, standalone use) loads it too.
  useEffect((): void => {
    if (catalogClient !== undefined && catalogClient !== null) useCatalogStore.getState().ensureLoaded(catalogClient);
  }, [catalogClient]);

  const warnings = useMemo(() => findRemovedModelWarnings(props.agents, saved), [props.agents, saved]);
  if (warnings.length === 0) return null;
  return (
    <ul data-testid="removed-model-warnings" role="status" className="flex flex-col gap-1 text-xs text-status-warning">
      {warnings.map((w) => (
        <li key={w.agent_id} data-testid={`removed-model-warning-${w.agent_id}`}>
          {t('modelsCatalog.removedWarning', { agent: w.agent_name, model: w.missing_model })}
          {w.suggested_replacements.length > 0 ? ` ${t('modelsCatalog.suggested', { models: w.suggested_replacements.slice(0, 3).join(', ') })}` : ''}
        </li>
      ))}
    </ul>
  );
}
