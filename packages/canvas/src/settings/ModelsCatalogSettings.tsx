import { useEffect, useMemo } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile, CatalogEntryProvenance, CatalogRefreshDiff, HarnessOverview, LoginState,
} from '@prometheon/contracts';
import {
  createCatalogApiClient, findRemovedModelWarnings, mergeHarnessCatalog, useAgentRosterStore, useCatalogStore,
} from '@prometheon/domain';
import type { CatalogApiClient } from '@prometheon/domain';
import { Badge, Button, Input } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';

const PROVENANCE: Record<CatalogEntryProvenance, { readonly label: string; readonly tone: BadgeTone }> = {
  shipped: { label: 'shipped', tone: 'neutral' },
  cli: { label: 'cli', tone: 'info' },
  user: { label: 'user', tone: 'accent' },
};
const LOGIN: Record<LoginState, { readonly label: string; readonly tone: BadgeTone }> = {
  signed_in: { label: 'Signed in', tone: 'success' },
  signed_out: { label: 'Signed out', tone: 'warning' },
  unknown: { label: 'Sign-in unknown', tone: 'neutral' },
};

function useCatalogClient(client: CatalogApiClient | undefined): CatalogApiClient {
  return useMemo(() => client ?? createCatalogApiClient(resolveApiBaseUrl()), [client]);
}

function DiffPreview(props: { readonly diffs: readonly CatalogRefreshDiff[]; readonly harnesses: readonly HarnessOverview[]; readonly onAccept: () => void; readonly onDiscard: () => void }): ReactElement {
  const { diffs, harnesses, onAccept, onDiscard } = props;
  const rows = diffs.flatMap((diff) => {
    const name = harnesses.find((h) => h.descriptor.harness_id === diff.harness_id)?.descriptor.display_name ?? diff.harness_id ?? '';
    return [
      ...diff.added.map((e) => ({ key: `${name}+${e.model.id}`, text: `${name}: added ${e.model.id}`, tone: 'success' as const })),
      ...diff.changed.map((c) => ({ key: `${name}~${c.after.id}`, text: `${name}: changed ${c.after.id}`, tone: 'info' as const })),
      ...diff.removed.map((e) => ({ key: `${name}-${e.model.id}`, text: `${name}: removed ${e.model.id}`, tone: 'warning' as const })),
    ];
  });
  return (
    <div data-testid="catalog-diff-preview" className="flex flex-col gap-3 rounded-md border border-border bg-card p-4">
      <p className="text-xs font-medium text-foreground">{rows.length === 0 ? 'The CLIs list no changes.' : 'Changes the CLIs report. Nothing is saved until you accept.'}</p>
      {rows.length > 0 ? (
        <ul className="flex flex-col gap-1">
          {rows.map((row) => <li key={row.key}><Badge tone={row.tone}>{row.text}</Badge></li>)}
        </ul>
      ) : null}
      <div className="flex gap-2">
        {rows.length > 0 ? <Button type="button" size="sm" variant="primary" testId="catalog-diff-accept" onClick={onAccept}>Accept changes</Button> : null}
        <Button type="button" size="sm" variant="ghost" testId="catalog-diff-discard" onClick={onDiscard}>{rows.length > 0 ? 'Discard' : 'Close'}</Button>
      </div>
    </div>
  );
}

export interface ModelsCatalogSettingsProps {
  readonly harnesses: readonly HarnessOverview[];
  readonly catalogClient?: CatalogApiClient | undefined;
  readonly onDirtyChange?: ((dirty: boolean) => void) | undefined;
}

/** Settings > Models: each harness's merged model list, editable labels and a confirmed CLI refresh. */
export function ModelsCatalogSettings(props: ModelsCatalogSettingsProps): ReactElement {
  const { harnesses, onDirtyChange } = props;
  const client = useCatalogClient(props.catalogClient);
  const { draft, dirty, error, pendingDiffs, discardEdits, save, previewRefresh, acceptRefresh, discardRefresh, editModel } = useCatalogStore();

  useEffect((): (() => void) => {
    const refetch = (): void => { void useCatalogStore.getState().load(client); };
    refetch();
    window.addEventListener('focus', refetch);
    return (): void => { window.removeEventListener('focus', refetch); };
  }, [client]);
  useEffect((): void => { onDirtyChange?.(dirty); }, [dirty, onDirtyChange]);

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex flex-col gap-1">
          <h2 id="settings-section-models-heading" className="text-sm font-semibold tracking-tight text-foreground">Models</h2>
          <p className="text-xs leading-relaxed text-muted-foreground">The models each CLI offers. Your label edits are kept over shipped and CLI entries.</p>
        </div>
        <div className="flex gap-2">
          {dirty ? <Button type="button" size="sm" variant="ghost" testId="catalog-discard-edits" onClick={(): void => { discardEdits(); }}>Discard edits</Button> : null}
          {dirty
            ? <Button type="button" size="sm" variant="primary" testId="catalog-save" onClick={(): void => { void save(client); }}>Save</Button>
            : <Button type="button" size="sm" variant="secondary" testId="catalog-refresh" onClick={(): void => { void previewRefresh(client); }}>Check CLIs for changes</Button>}
        </div>
      </div>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      {pendingDiffs !== null ? (
        <DiffPreview diffs={pendingDiffs} harnesses={harnesses} onAccept={(): void => { void acceptRefresh(client); }} onDiscard={(): void => { discardRefresh(); }} />
      ) : null}
      {harnesses.map(({ descriptor, detection }) => {
        const entries = mergeHarnessCatalog(descriptor.models, draft?.harnesses?.[descriptor.harness_id]);
        const capabilities = Object.entries(descriptor.capabilities).filter(([, on]) => on).map(([name]) => name.replaceAll('_', ' '));
        const login = LOGIN[detection.login];
        return (
          <div key={descriptor.harness_id} data-testid={`catalog-harness-${descriptor.harness_id}`} className="flex flex-col gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-xs font-semibold text-foreground">{descriptor.display_name}</span>
              <Badge tone={login.tone} testId={`catalog-login-${descriptor.harness_id}`}>{login.label}</Badge>
            </div>
            {capabilities.length > 0 ? <p className="text-[11px] text-muted-foreground">{capabilities.join(' · ')}</p> : null}
            <ul className="flex flex-col gap-1.5">
              {entries.map(({ model, provenance, removed }) => (
                <li key={model.id} className="flex items-center gap-3">
                  <Input
                    value={model.label} ariaLabel={`Label for ${model.id}`} testId={`catalog-label-${model.id}`} className="h-8 max-w-56 text-xs"
                    onChange={(event): void => { editModel(descriptor.harness_id, { ...model, label: event.target.value }); }}
                  />
                  <span className="font-mono text-[11px] text-muted-foreground">{model.id}</span>
                  <Badge tone={PROVENANCE[provenance].tone} testId={`catalog-provenance-${model.id}`}>{PROVENANCE[provenance].label}</Badge>
                  {model.efforts.length > 0 ? <span className="text-[11px] text-muted-foreground">{model.efforts.join(' / ')}</span> : null}
                  {removed === true ? <Badge tone="warning">no longer listed</Badge> : null}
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
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  readonly catalogClient?: CatalogApiClient | undefined;
}

/** Advisory notes for agents whose model a CLI no longer lists. Never changes an agent. */
export function RemovedModelWarnings(props: RemovedModelWarningsProps): ReactElement | null {
  const rosterHarnesses = useAgentRosterStore((s) => s.harnesses);
  const harnesses = props.harnesses ?? rosterHarnesses;
  const { catalogClient } = props;
  const saved = useCatalogStore((s) => s.saved);
  // The app shell loads the catalog once; a client given here (tests, standalone use) loads it too.
  useEffect((): void => {
    if (catalogClient !== undefined) useCatalogStore.getState().ensureLoaded(catalogClient);
  }, [catalogClient]);

  const warnings = useMemo(() => findRemovedModelWarnings(props.agents, harnesses, saved), [props.agents, harnesses, saved]);
  if (warnings.length === 0) return null;
  return (
    <ul data-testid="removed-model-warnings" role="status" className="flex flex-col gap-1 text-xs text-status-warning">
      {warnings.map((w) => (
        <li key={w.agent_id} data-testid={`removed-model-warning-${w.agent_id}`}>
          {`${w.agent_name} uses ${w.missing_model}, which its CLI no longer lists.`}
          {w.suggested_replacements.length > 0 ? ` Suggested: ${w.suggested_replacements.slice(0, 3).join(', ')}.` : ''}
        </li>
      ))}
    </ul>
  );
}
