import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BuilderDraft,
  BuilderDraftAgent,
  BuilderElementRationale,
  BuilderSavePreview,
  FlowGraph,
  PluginRegistry,
} from '@prometheon/contracts';
import { turnRoundFlowEngine, useFlowGraphStore } from '@prometheon/domain';
import { Badge, Tabs, TabsContent, TabsList, TabsTrigger } from '@prometheon/ui';
import { FlowCanvas } from '../FlowCanvas';

export type BuilderPreviewTab = 'team' | 'agents' | 'changes';

export interface BuilderDraftPreviewProps {
  readonly draft: BuilderDraft | null;
  readonly savePreview?: BuilderSavePreview | null | undefined;
  readonly registry: PluginRegistry;
}

function summarizeAgentTools(tools: BuilderDraftAgent['config']['tools']): string {
  const enabled: string[] = [];
  if (tools.read) enabled.push('read');
  if (tools.edit) enabled.push('edit');
  if (tools.shell) enabled.push('shell');
  if (tools.web) enabled.push('web');
  if (tools.library_item_ids.length > 0) enabled.push(`${String(tools.library_item_ids.length)} library`);
  return enabled.length > 0 ? enabled.join(', ') : 'No tools';
}

function buildFallbackSummary(draft: BuilderDraft | null): readonly string[] {
  if (draft === null) return [];
  return [
    ...(draft.current.agents ?? []).map((a) => `${a.is_new ? 'Create' : 'Update'} agent "${a.config.name}" (${a.config.provider} · ${a.config.model})`),
    ...(draft.current.flows ?? []).map((f) => `${f.is_new ? 'Create' : 'Update'} flow "${f.config.name}" (${String(f.config.turns.length)} steps)`),
  ];
}

function isPreviewTab(value: string): value is BuilderPreviewTab {
  return value === 'team' || value === 'agents' || value === 'changes';
}

export function BuilderDraftPreview(props: BuilderDraftPreviewProps): ReactElement {
  const { draft, savePreview = null, registry } = props;
  const [activeTab, setActiveTab] = useState<BuilderPreviewTab>('team');

  const agents: readonly BuilderDraftAgent[] = draft?.current.agents ?? [];
  const rationales: readonly BuilderElementRationale[] = draft?.current.rationales ?? [];
  const primaryFlow = draft?.current.flows?.[0] ?? null;

  const compiled = useMemo<{ readonly graph: FlowGraph | null; readonly error: string | null }>(() => {
    if (primaryFlow === null) return { graph: null, error: null };
    try {
      return { graph: turnRoundFlowEngine.compileConfigToGraph(primaryFlow.config), error: null };
    } catch (err: unknown) {
      return { graph: null, error: err instanceof Error ? err.message : 'Unable to compile drafted flow.' };
    }
  }, [primaryFlow]);

  useEffect(() => {
    if (compiled.graph !== null) {
      useFlowGraphStore.getState().loadFlow(compiled.graph, primaryFlow?.base_revision ?? null);
    }
  }, [compiled.graph, primaryFlow?.base_revision]);

  const changeSummary = useMemo<readonly string[]>(() => {
    if (savePreview !== null && savePreview.human_summary.length > 0) return savePreview.human_summary;
    return buildFallbackSummary(draft);
  }, [draft, savePreview]);

  const jsonDiff = useMemo<string>(() => {
    if (savePreview !== null && savePreview.json_diff.trim().length > 0) return savePreview.json_diff;
    return draft === null ? '{}' : JSON.stringify(draft.current, null, 2);
  }, [draft, savePreview]);

  if (draft === null) {
    return (
      <div data-testid="builder-preview-empty" className="flex flex-1 items-center justify-center rounded-lg border border-dashed border-border bg-muted/40 p-6 text-center text-xs text-muted-foreground">
        Describe the team or agent you want to create and the draft preview will appear here.
      </div>
    );
  }

  return (
    <Tabs
      value={activeTab}
      onValueChange={(next): void => { if (isPreviewTab(next)) setActiveTab(next); }}
      testId="builder-preview-tabs"
      className="flex min-h-0 flex-1 flex-col gap-3"
    >
      <TabsList ariaLabel="Draft preview sections" className="w-full justify-start">
        <TabsTrigger value="team" testId="builder-preview-tab-team">Team</TabsTrigger>
        <TabsTrigger value="agents" testId="builder-preview-tab-agents">Agents</TabsTrigger>
        <TabsTrigger value="changes" testId="builder-preview-tab-changes">Changes</TabsTrigger>
      </TabsList>

      <TabsContent value="team" testId="builder-preview-panel-team" className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1">
        {compiled.graph !== null ? (
          <div data-testid="builder-team-flow-preview" aria-label="Drafted flow preview" className="pointer-events-none relative h-64 w-full overflow-hidden rounded-lg border border-border bg-canvas select-none">
            <FlowCanvas registry={registry} edgeMode="Forward" />
          </div>
        ) : compiled.error !== null ? (
          <div className="rounded-lg border border-status-error/40 bg-status-error/10 p-3 text-xs text-status-error">{compiled.error}</div>
        ) : (
          <div className="rounded-lg border border-dashed border-border bg-muted/40 p-4 text-xs text-muted-foreground">
            No flow drafted yet. Check the Agents tab or ask the Builder to compose a flow.
          </div>
        )}

        <section data-testid="builder-team-rationales" className="space-y-2">
          <h4 className="text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">Element rationales</h4>
          {rationales.length === 0 ? (
            <p className="text-xs text-muted-foreground">No design rationales recorded yet.</p>
          ) : (
            <ul className="space-y-2">
              {rationales.map((item, idx) => (
                <li key={`${item.target_kind}:${item.target_id}:${String(idx)}`} data-testid={`builder-rationale-${item.target_id}`} className="rounded-lg border border-border bg-card p-2.5 text-card-foreground">
                  <div className="mb-1 flex items-center gap-1.5">
                    <Badge variant="outline">{item.target_kind}</Badge>
                    <span className="truncate font-mono text-[11px] font-medium text-foreground">{item.target_id}</span>
                  </div>
                  <p className="text-xs leading-relaxed text-muted-foreground">{item.rationale}</p>
                </li>
              ))}
            </ul>
          )}
        </section>
      </TabsContent>

      <TabsContent value="agents" testId="builder-preview-panel-agents" className="min-h-0 flex-1 space-y-2 overflow-y-auto pr-1">
        {agents.length === 0 ? (
          <div className="rounded-lg border border-dashed border-border bg-muted/40 p-4 text-xs text-muted-foreground">No agents drafted yet.</div>
        ) : (
          agents.map((agent) => (
            <article key={agent.agent_id} data-testid={`builder-draft-agent-${agent.agent_id}`} className="space-y-1.5 rounded-lg border border-border bg-card p-3 text-card-foreground">
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  <h4 className="truncate text-xs font-semibold text-foreground">{agent.config.name}</h4>
                  <p className="truncate text-[11px] text-muted-foreground">{agent.config.role}</p>
                </div>
                <Badge tone={agent.is_new ? 'info' : 'warning'}>{agent.is_new ? 'New' : 'Modified'}</Badge>
              </div>
              <div className="font-mono text-[11px] text-muted-foreground">{`${agent.config.provider} · ${agent.config.model}`}</div>
              <div className="text-[11px] text-muted-foreground">
                <span className="font-medium text-foreground">Tools: </span>
                <span>{summarizeAgentTools(agent.config.tools)}</span>
              </div>
            </article>
          ))
        )}
      </TabsContent>

      <TabsContent value="changes" testId="builder-preview-panel-changes" className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1">
        <section className="space-y-1.5">
          <h4 className="text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">Proposed changes</h4>
          {changeSummary.length === 0 ? (
            <p className="text-xs text-muted-foreground">No pending changes in this draft.</p>
          ) : (
            <ul data-testid="builder-changes-summary" className="space-y-1 rounded-lg border border-border bg-card p-2.5 text-xs text-card-foreground">
              {changeSummary.map((line, idx) => (
                <li key={`${String(idx)}:${line}`} className="flex items-start gap-1.5">
                  <span aria-hidden="true" className="text-primary">•</span>
                  <span>{line}</span>
                </li>
              ))}
            </ul>
          )}
        </section>
        <section className="space-y-1.5">
          <h4 className="text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">Config diff</h4>
          <pre data-testid="builder-changes-json-diff" className="max-h-80 overflow-auto rounded-lg border border-border bg-muted p-3 font-mono text-[11px] leading-relaxed text-foreground">
            {jsonDiff}
          </pre>
        </section>
      </TabsContent>
    </Tabs>
  );
}
