import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { ALL_CLI_PROVIDER_IDS } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  DetectedProvider,
  ProjectId,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { Spec002ApiError, mapApiErrorsToFields } from '@prometheon/domain';
import {
  AgentCard,
  AgentProfileForm,
  getDefaultProviderDisplayName,
} from '@prometheon/nodes';
import { Badge, Button, DrawerShell, ErrorBanner } from '@prometheon/ui';
import {
  Bot,
  CheckCircle2,
  CircleSlash,
  Plus,
  RefreshCw,
  ShieldCheck,
  Terminal,
} from 'lucide-react';
import { extractSubmissionError } from './shared';

export type AgentScopeFilter = 'all' | 'global' | 'project';

export interface AgentsTabProps {
  readonly projectId: ProjectId | null;
  readonly projectName?: string | undefined;
  readonly agents: readonly AgentProfile[];
  readonly providers: readonly DetectedProvider[];
  readonly loadingProviders?: boolean | undefined;
  readonly loadingAgents?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onRefreshProviders: () => Promise<readonly DetectedProvider[] | void> | void;
  readonly onCreateAgent: (
    req: CreateAgentProfileRequest,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onUpdateAgent: (
    id: AgentId,
    req: UpdateAgentProfileRequest,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onDuplicateAgent: (
    agent: AgentProfile,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onDeleteAgent: (
    id: AgentId,
  ) => Promise<boolean | void> | void;
  readonly onClearErrors?: (() => void) | undefined;
}

type DrawerState =
  | { readonly mode: 'create' }
  | { readonly mode: 'edit'; readonly agent: AgentProfile };

interface ProviderStripEntry {
  readonly id: DetectedProvider['id'];
  readonly displayName: string;
  readonly installed: boolean;
  readonly version: string | null;
}

const SCOPE_FILTER_OPTIONS: readonly {
  readonly id: AgentScopeFilter;
  readonly label: string;
}[] = [
  { id: 'all', label: 'All' },
  { id: 'global', label: 'Global Library' },
  { id: 'project', label: 'Project Only' },
];

function buildProviderStripEntries(
  providers: readonly DetectedProvider[],
): readonly ProviderStripEntry[] {
  return ALL_CLI_PROVIDER_IDS.map((id) => {
    const matched = providers.find((provider) => provider.id === id);
    if (matched !== undefined) {
      return {
        id,
        displayName:
          matched.display_name.trim().length > 0
            ? matched.display_name
            : getDefaultProviderDisplayName(id),
        installed: matched.installed,
        version:
          matched.version !== undefined &&
          matched.version !== null &&
          matched.version.trim().length > 0
            ? matched.version.trim()
            : null,
      };
    }
    return {
      id,
      displayName: getDefaultProviderDisplayName(id),
      installed: false,
      version: null,
    };
  });
}

function collectRosterErrorMessages(err: unknown): readonly string[] {
  if (err instanceof Spec002ApiError) {
    const messages: string[] = [];
    const trimmedDetail = err.detail.trim();
    if (trimmedDetail.length > 0) {
      messages.push(trimmedDetail);
    }
    for (const fieldErr of err.fields) {
      const msg = fieldErr.message.trim();
      if (msg.length > 0 && !messages.includes(msg)) {
        messages.push(msg);
      }
    }
    return messages.length > 0
      ? messages
      : [`Request failed with HTTP ${String(err.status)}.`];
  }
  const extracted = extractSubmissionError(err);
  const messages: string[] = [extracted.errorMessage];
  for (const fieldMsg of Object.values(extracted.fieldErrors)) {
    const trimmed = fieldMsg.trim();
    if (trimmed.length > 0 && !messages.includes(trimmed)) {
      messages.push(trimmed);
    }
  }
  return messages;
}

function extractFormErrors(err: unknown): Record<string, string> {
  if (err instanceof Spec002ApiError) {
    const mapped = mapApiErrorsToFields(err.fields);
    if (Object.keys(mapped).length > 0) {
      return mapped;
    }
    return {
      _form:
        err.detail.trim().length > 0
          ? err.detail.trim()
          : `Request failed with HTTP ${String(err.status)}.`,
    };
  }
  const extracted = extractSubmissionError(err);
  if (Object.keys(extracted.fieldErrors).length > 0) {
    return extracted.fieldErrors;
  }
  return { _form: extracted.errorMessage };
}

function filterAgentsByScope(
  agents: readonly AgentProfile[],
  projectId: ProjectId | null,
  scopeFilter: AgentScopeFilter,
): readonly AgentProfile[] {
  if (projectId === null) {
    return agents.filter(
      (agent) => agent.project_id === undefined || agent.project_id === null,
    );
  }

  const inWorkspaceScope = agents.filter((agent) => {
    const owner = agent.project_id ?? null;
    return owner === null || owner === projectId;
  });

  switch (scopeFilter) {
    case 'all':
      return inWorkspaceScope;
    case 'global':
      return inWorkspaceScope.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      );
    case 'project':
      return inWorkspaceScope.filter((agent) => agent.project_id === projectId);
    default:
      return scopeFilter satisfies never;
  }
}

export function AgentsTab(props: AgentsTabProps): ReactElement {
  const {
    projectId,
    projectName,
    agents,
    providers,
    loadingProviders = false,
    loadingAgents = false,
    errorMessage,
    fieldErrors,
    onRefreshProviders,
    onCreateAgent,
    onUpdateAgent,
    onDuplicateAgent,
    onDeleteAgent,
    onClearErrors,
  } = props;

  const [scopeFilter, setScopeFilter] = useState<AgentScopeFilter>('all');
  const [drawerState, setDrawerState] = useState<DrawerState | null>(null);
  const [refreshingProviders, setRefreshingProviders] =
    useState<boolean>(false);
  const [submittingForm, setSubmittingForm] = useState<boolean>(false);
  const [rosterErrors, setRosterErrors] = useState<readonly string[]>([]);
  const [localFormErrors, setLocalFormErrors] = useState<
    Record<string, string>
  >({});

  const isProjectContext = projectId !== null && projectId.trim().length > 0;
  const effectiveScopeFilter: AgentScopeFilter = isProjectContext
    ? scopeFilter
    : 'global';

  const providerStrip = useMemo<readonly ProviderStripEntry[]>(
    () => buildProviderStripEntries(providers),
    [providers],
  );

  const installedCount = useMemo<number>(
    () => providerStrip.filter((entry) => entry.installed).length,
    [providerStrip],
  );

  const workspaceAgents = useMemo<readonly AgentProfile[]>(() => {
    if (!isProjectContext) {
      return agents.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      );
    }
    return agents.filter((agent) => {
      const owner = agent.project_id ?? null;
      return owner === null || owner === projectId;
    });
  }, [agents, isProjectContext, projectId]);

  const globalCount = useMemo<number>(
    () =>
      workspaceAgents.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      ).length,
    [workspaceAgents],
  );

  const projectOnlyCount = useMemo<number>(
    () =>
      isProjectContext
        ? workspaceAgents.filter((agent) => agent.project_id === projectId)
            .length
        : 0,
    [workspaceAgents, isProjectContext, projectId],
  );

  const visibleAgents = useMemo<readonly AgentProfile[]>(
    () =>
      filterAgentsByScope(
        agents,
        isProjectContext ? projectId : null,
        effectiveScopeFilter,
      ),
    [agents, isProjectContext, projectId, effectiveScopeFilter],
  );

  const rosterBannerMessages = useMemo<readonly string[]>(() => {
    if (rosterErrors.length > 0) {
      return rosterErrors;
    }
    if (drawerState !== null) {
      return [];
    }
    const messages: string[] = [];
    if (
      errorMessage !== undefined &&
      errorMessage !== null &&
      errorMessage.trim().length > 0
    ) {
      messages.push(errorMessage.trim());
    }
    if (fieldErrors !== undefined) {
      for (const msg of Object.values(fieldErrors)) {
        const trimmed = msg.trim();
        if (trimmed.length > 0 && !messages.includes(trimmed)) {
          messages.push(trimmed);
        }
      }
    }
    return messages;
  }, [rosterErrors, drawerState, errorMessage, fieldErrors]);

  const drawerServerErrors = useMemo<Readonly<Record<string, string>>>(() => {
    const merged: Record<string, string> = {
      ...(fieldErrors ?? {}),
      ...localFormErrors,
    };
    if (
      drawerState !== null &&
      Object.keys(merged).length === 0 &&
      errorMessage !== undefined &&
      errorMessage !== null &&
      errorMessage.trim().length > 0
    ) {
      merged['_form'] = errorMessage.trim();
    }
    return merged;
  }, [fieldErrors, localFormErrors, drawerState, errorMessage]);

  function handleDismissRosterError(): void {
    setRosterErrors([]);
    onClearErrors?.();
  }

  function handleOpenCreateDrawer(): void {
    setLocalFormErrors({});
    setRosterErrors([]);
    onClearErrors?.();
    setDrawerState({ mode: 'create' });
  }

  function handleOpenEditDrawer(agent: AgentProfile): void {
    setLocalFormErrors({});
    setRosterErrors([]);
    onClearErrors?.();
    setDrawerState({ mode: 'edit', agent });
  }

  function handleCloseDrawer(): void {
    setDrawerState(null);
    setLocalFormErrors({});
    onClearErrors?.();
  }

  async function runRefreshProviders(): Promise<void> {
    setRosterErrors([]);
    onClearErrors?.();
    setRefreshingProviders(true);
    try {
      await onRefreshProviders();
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
    } finally {
      setRefreshingProviders(false);
    }
  }

  async function runDuplicateAgent(agent: AgentProfile): Promise<void> {
    setRosterErrors([]);
    onClearErrors?.();
    try {
      await onDuplicateAgent(agent);
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
    }
  }

  async function runDeleteAgent(agent: AgentProfile): Promise<void> {
    setRosterErrors([]);
    onClearErrors?.();
    try {
      await onDeleteAgent(agent.id);
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
    }
  }

  async function handleFormSubmit(
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ): Promise<void> {
    if (drawerState === null) {
      return;
    }
    setLocalFormErrors({});
    onClearErrors?.();
    setSubmittingForm(true);

    try {
      if (drawerState.mode === 'edit') {
        const updatePayload: UpdateAgentProfileRequest = {
          name: payload.name,
          role: payload.role,
          avatar_cas_hash: payload.avatar_cas_hash ?? null,
          runtime: payload.runtime,
          output_contract: payload.output_contract,
          budgets: payload.budgets,
        };
        const updated = await onUpdateAgent(drawerState.agent.id, updatePayload);
        if (updated !== null) {
          setDrawerState(null);
        }
      } else {
        const targetProjectId =
          'project_id' in payload
            ? (payload.project_id ?? null)
            : isProjectContext
              ? projectId
              : null;
        const createPayload: CreateAgentProfileRequest = {
          project_id: targetProjectId,
          name: payload.name,
          role: payload.role,
          avatar_cas_hash: payload.avatar_cas_hash ?? null,
          runtime: payload.runtime,
          output_contract: payload.output_contract,
          budgets: payload.budgets,
        };
        const created = await onCreateAgent(createPayload);
        if (created !== null) {
          setDrawerState(null);
        }
      }
    } catch (err: unknown) {
      setLocalFormErrors(extractFormErrors(err));
    } finally {
      setSubmittingForm(false);
    }
  }

  function getScopeCount(scope: AgentScopeFilter): number {
    switch (scope) {
      case 'all':
        return workspaceAgents.length;
      case 'global':
        return globalCount;
      case 'project':
        return projectOnlyCount;
      default:
        return scope satisfies never;
    }
  }

  const isRefreshing = loadingProviders || refreshingProviders;

  return (
    <section
      data-testid="agents-tab"
      data-scope={isProjectContext ? 'project' : 'global'}
      className="flex min-h-0 flex-1 overflow-hidden bg-slate-950"
    >
      <div className="prometheon-sidebar-scroll min-w-0 flex-1 overflow-y-auto p-6">
        <div className="mx-auto max-w-6xl space-y-5">
          {/* Header Bar */}
          <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-4">
            <div className="space-y-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <span
                  aria-hidden="true"
                  className="flex h-7 w-7 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
                >
                  <Bot className="h-4 w-4" />
                </span>
                <h2 className="text-lg font-semibold tracking-tight text-slate-100">
                  {isProjectContext ? 'Agent Roster' : 'Global Agent Library'}
                </h2>
                <Badge tone="neutral" testId="agents-count-badge">
                  {`${String(visibleAgents.length)} agent${visibleAgents.length === 1 ? '' : 's'}`}
                </Badge>
                <Badge tone="success" testId="agents-zero-credential-badge">
                  <ShieldCheck className="h-3 w-3 shrink-0" aria-hidden="true" />
                  <span>Host CLIs · Zero Credentials</span>
                </Badge>
              </div>
              <p className="max-w-2xl text-xs text-slate-400">
                {isProjectContext
                  ? `Reusable Global Library profiles and project-specific workers available for ${projectName ?? 'this workspace'}.`
                  : 'Shared Agent Profiles reusable across every Project workspace and Base Flow role slot.'}
              </p>
            </div>

            <Button
              variant="primary"
              size="sm"
              onClick={handleOpenCreateDrawer}
              testId="new-agent-button"
            >
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>+ New Agent</span>
            </Button>
          </header>

          {/* Detected Host CLIs Strip */}
          <div
            data-testid="detected-providers-strip"
            className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-slate-800 bg-slate-900/70 px-4 py-3"
          >
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
              <span className="inline-flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider text-slate-400">
                <Terminal className="h-3.5 w-3.5 text-cyan-400" aria-hidden="true" />
                <span>
                  {`Host CLIs (${String(installedCount)}/${String(providerStrip.length)})`}
                </span>
              </span>

              <div className="flex flex-wrap items-center gap-1.5">
                {providerStrip.map((entry) => (
                  <Badge
                    key={entry.id}
                    tone={entry.installed ? 'success' : 'neutral'}
                    testId={`provider-pill-${entry.id}`}
                    className={
                      entry.installed
                        ? 'font-mono text-[11px]'
                        : 'font-mono text-[11px] opacity-65'
                    }
                  >
                    {entry.installed ? (
                      <CheckCircle2
                        className="h-3 w-3 shrink-0 text-emerald-400"
                        aria-hidden="true"
                      />
                    ) : (
                      <CircleSlash
                        className="h-3 w-3 shrink-0 text-slate-500"
                        aria-hidden="true"
                      />
                    )}
                    <span>{entry.displayName}</span>
                    {entry.installed && entry.version !== null ? (
                      <span className="text-emerald-300/90">
                        {entry.version}
                      </span>
                    ) : !entry.installed ? (
                      <span className="text-slate-500">Uninstalled</span>
                    ) : null}
                  </Badge>
                ))}
              </div>
            </div>

            <Button
              variant="secondary"
              size="sm"
              disabled={isRefreshing}
              onClick={(): void => {
                void runRefreshProviders();
              }}
              testId="refresh-clis-button"
            >
              <RefreshCw
                className={
                  isRefreshing ? 'h-3.5 w-3.5 animate-spin' : 'h-3.5 w-3.5'
                }
                aria-hidden="true"
              />
              <span>{isRefreshing ? 'Refreshing...' : 'Refresh CLIs'}</span>
            </Button>
          </div>

          <ErrorBanner
            title="Agent Roster Error"
            messages={rosterBannerMessages}
            onDismiss={handleDismissRosterError}
            testId="agents-error-banner"
          />

          {/* Scope Filter Tabs (Project Context Only) */}
          {isProjectContext ? (
            <div
              role="tablist"
              aria-label="Filter agents by scope"
              data-testid="agent-scope-filter-tabs"
              className="flex flex-wrap items-center gap-1.5"
            >
              {SCOPE_FILTER_OPTIONS.map((option) => {
                const isSelected = effectiveScopeFilter === option.id;
                const count = getScopeCount(option.id);
                return (
                  <button
                    key={option.id}
                    type="button"
                    role="tab"
                    aria-selected={isSelected}
                    data-testid={`agent-scope-tab-${option.id}`}
                    onClick={(): void => {
                      setScopeFilter(option.id);
                    }}
                    className={
                      isSelected
                        ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-lg border border-cyan-500/50 bg-cyan-500/15 px-3 py-1.5 text-xs font-medium text-cyan-200 transition-colors'
                        : 'inline-flex cursor-pointer items-center gap-1.5 rounded-lg border border-slate-800 bg-slate-900/70 px-3 py-1.5 text-xs font-medium text-slate-400 transition-colors hover:border-slate-700 hover:text-slate-200'
                    }
                  >
                    <span>{option.label}</span>
                    <span className="rounded-full bg-slate-950/70 px-1.5 py-0.5 font-mono text-[10px] text-slate-300">
                      {String(count)}
                    </span>
                  </button>
                );
              })}
            </div>
          ) : null}

          {/* Agent Roster Grid */}
          {loadingAgents ? (
            <p
              data-testid="agents-loading"
              className="py-6 text-xs text-slate-400"
            >
              Loading agent profiles...
            </p>
          ) : visibleAgents.length === 0 ? (
            <div
              data-testid="agents-empty-state"
              className="rounded-xl border border-dashed border-slate-800 bg-slate-900/40 p-8 text-center space-y-2"
            >
              <p className="text-sm font-medium text-slate-200">
                No agent profiles in this view
              </p>
              <p className="text-xs text-slate-400">
                Create an Agent Profile backed by an installed host CLI to bind
                it onto Base Flow role slots.
              </p>
              <div className="pt-2">
                <Button
                  variant="primary"
                  size="sm"
                  onClick={handleOpenCreateDrawer}
                  testId="empty-new-agent-button"
                >
                  <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>+ New Agent</span>
                </Button>
              </div>
            </div>
          ) : (
            <div
              data-testid="agents-roster-grid"
              className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3"
            >
              {visibleAgents.map((agent) => {
                const isProjectScoped =
                  agent.project_id !== undefined && agent.project_id !== null;
                return (
                  <AgentCard
                    key={agent.id}
                    agent={agent}
                    providers={providers}
                    scopeLabel={isProjectScoped ? 'Project' : 'Global'}
                    onEdit={handleOpenEditDrawer}
                    onDuplicate={(selected): void => {
                      void runDuplicateAgent(selected);
                    }}
                    onDelete={(selected): void => {
                      void runDeleteAgent(selected);
                    }}
                  />
                );
              })}
            </div>
          )}
        </div>
      </div>

      {/* Right-Side Create / Edit Agent Drawer */}
      {drawerState !== null ? (
        <DrawerShell
          title={
            drawerState.mode === 'edit'
              ? `Edit Agent · ${drawerState.agent.name}`
              : 'New Agent Profile'
          }
          subtitle={
            drawerState.mode === 'edit'
              ? drawerState.agent.id
              : isProjectContext
                ? 'Save to Global Library or this Project'
                : 'Global Agent Library'
          }
          onClose={handleCloseDrawer}
          testId="agent-profile-drawer"
        >
          <AgentProfileForm
            initialAgent={
              drawerState.mode === 'edit' ? drawerState.agent : null
            }
            projectId={isProjectContext ? projectId : null}
            providers={providers}
            existingAgents={agents}
            serverErrors={drawerServerErrors}
            submitting={submittingForm}
            onSubmit={handleFormSubmit}
            onCancel={handleCloseDrawer}
          />
        </DrawerShell>
      ) : null}
    </section>
  );
}
