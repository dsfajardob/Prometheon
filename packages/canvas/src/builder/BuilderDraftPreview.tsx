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
import { Badge, Tabs, TabsContent, TabsList, TabsTrigger, formatNumber, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { FlowCanvas } from '../FlowCanvas';

export type BuilderPreviewTab = 'team' | 'agents' | 'changes';

export interface BuilderDraftPreviewProps {
  readonly draft: BuilderDraft | null;
  readonly savePreview?: BuilderSavePreview | null | undefined;
  readonly registry: PluginRegistry;
}

function summarizeAgentTools(tools: BuilderDraftAgent['config']['tools'], locale: Locale): string {
  const enabled: string[] = [];
  if (tools.read) enabled.push(translate(locale, 'agentCard.tool.read'));
  if (tools.edit) enabled.push(translate(locale, 'agentCard.tool.edit'));
  if (tools.shell) enabled.push(translate(locale, 'agentCard.tool.shell'));
  if (tools.web) enabled.push(translate(locale, 'agentCard.tool.web'));
  if (tools.library_item_ids.length > 0) enabled.push(translate(locale, 'builder.preview.libraryTools', { n: formatNumber(tools.library_item_ids.length, locale) }));
  return enabled.length > 0 ? enabled.join(', ') : translate(locale, 'builder.preview.noTools');
}

function buildFallbackSummary(draft: BuilderDraft | null, locale: Locale): readonly string[] {
  if (draft === null) return [];
  return [
    ...(draft.current.agents ?? []).map((a) => translate(locale, a.is_new ? 'builder.preview.createAgent' : 'builder.preview.updateAgent', { name: a.config.name, cli: `${a.config.provider} · ${a.config.model}` })),
    ...(draft.current.flows ?? []).map((f) => translate(locale, flowChangeKey(f.is_new, f.config.turns.length), { name: f.config.name, n: formatNumber(f.config.turns.length, locale) })),
  ];
}

function flowChangeKey(isNew: boolean, steps: number): 'builder.preview.createFlow.one' | 'builder.preview.createFlow.other' | 'builder.preview.updateFlow.one' | 'builder.preview.updateFlow.other' {
  if (isNew) return steps === 1 ? 'builder.preview.createFlow.one' : 'builder.preview.createFlow.other';
  return steps === 1 ? 'builder.preview.updateFlow.one' : 'builder.preview.updateFlow.other';
}

function isPreviewTab(value: string): value is BuilderPreviewTab {
  return value === 'team' || value === 'agents' || value === 'changes';
}

export function BuilderDraftPreview(props: BuilderDraftPreviewProps): ReactElement {
  const { draft, savePreview = null, registry } = props;
  const [activeTab, setActiveTab] = useState<BuilderPreviewTab>('team');
  const { locale, t } = useI18n();

  const agents: readonly BuilderDraftAgent[] = draft?.current.agents ?? [];
  const rationales: readonly BuilderElementRationale[] = draft?.current.rationales ?? [];
  const primaryFlow = draft?.current.flows?.[0] ?? null;

  const compiled = useMemo<{ readonly graph: FlowGraph | null; readonly error: string | null }>(() => {
    if (primaryFlow === null) return { graph: null, error: null };
    try {
      return { graph: turnRoundFlowEngine.compileConfigToGraph(primaryFlow.config), error: null };
    } catch (err: unknown) {
      return { graph: null, error: err instanceof Error ? err.message : translate(getLocale(), 'builder.preview.compileFailed') };
    }
  }, [primaryFlow]);

  useEffect(() => {
    if (compiled.graph !== null) {
      useFlowGraphStore.getState().loadFlow(compiled.graph, primaryFlow?.base_revision ?? null);
    }
  }, [compiled.graph, primaryFlow?.base_revision]);

  const changeSummary = useMemo<readonly string[]>(() => {
    if (savePreview !== null && savePreview.human_summary.length > 0) return savePreview.human_summary;
    return buildFallbackSummary(draft, locale);
  }, [draft, savePreview, locale]);

  const jsonDiff = useMemo<string>(() => {
    if (savePreview !== null && savePreview.json_diff.trim().length > 0) return savePreview.json_diff;
    return draft === null ? '{}' : JSON.stringify(draft.current, null, 2);
  }, [draft, savePreview]);

  if (draft === null) {
    return (
      <div {...part('empty')} data-testid="builder-preview-empty" className="flex flex-1 items-center justify-center rounded-lg border border-dashed border-border bg-muted/40 p-6 text-center text-xs text-muted-foreground">
        {t('builder.preview.empty')}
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
      <TabsList ariaLabel={t('builder.preview.sections')} className="w-full justify-start">
        <TabsTrigger value="team" testId="builder-preview-tab-team">{t('builder.preview.team')}</TabsTrigger>
        <TabsTrigger value="agents" testId="builder-preview-tab-agents">{t('builder.preview.agents')}</TabsTrigger>
        <TabsTrigger value="changes" testId="builder-preview-tab-changes">{t('builder.preview.changes')}</TabsTrigger>
      </TabsList>

      <TabsContent value="team" testId="builder-preview-panel-team" className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1">
        {compiled.graph !== null ? (
          <div {...part('well')} data-testid="builder-team-flow-preview" aria-label={t('builder.preview.flowPreview')} className="pointer-events-none relative h-64 w-full overflow-hidden rounded-lg border border-border bg-canvas select-none">
            <FlowCanvas registry={registry} edgeMode="Forward" />
          </div>
        ) : compiled.error !== null ? (
          <div className="rounded-lg border border-status-error/40 bg-status-error/10 p-3 text-xs text-status-error">{compiled.error}</div>
        ) : (
          <div {...part('empty')} className="rounded-lg border border-dashed border-border bg-muted/40 p-4 text-xs text-muted-foreground">
            {t('builder.preview.noFlow')}
          </div>
        )}

        <section data-testid="builder-team-rationales" className="space-y-2">
          <h4 className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">{t('builder.preview.rationales')}</h4>
          {rationales.length === 0 ? (
            <p className="text-xs text-muted-foreground">{t('builder.preview.noRationales')}</p>
          ) : (
            <ul className="space-y-2">
              {rationales.map((item, idx) => (
                <li key={`${item.target_kind}:${item.target_id}:${String(idx)}`} {...part('card')} data-testid={`builder-rationale-${item.target_id}`} className="rounded-lg border border-border bg-card p-2.5 text-card-foreground">
                  <div className="mb-1 flex items-center gap-1.5">
                    <Badge variant="outline">{item.target_kind}</Badge>
                    <span className="truncate font-mono text-2xs font-medium text-foreground">{item.target_id}</span>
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
          <div {...part('empty')} className="rounded-lg border border-dashed border-border bg-muted/40 p-4 text-xs text-muted-foreground">{t('builder.preview.noAgents')}</div>
        ) : (
          agents.map((agent) => (
            <article key={agent.agent_id} {...part('card')} data-testid={`builder-draft-agent-${agent.agent_id}`} className="space-y-1.5 rounded-lg border border-border bg-card p-3 text-card-foreground">
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  <h4 className="truncate text-xs font-semibold text-foreground">{agent.config.name}</h4>
                  <p className="truncate text-2xs text-muted-foreground">{agent.config.role}</p>
                </div>
                <Badge tone={agent.is_new ? 'info' : 'warning'}>{t(agent.is_new ? 'builder.preview.new' : 'builder.preview.modified')}</Badge>
              </div>
              <div className="font-mono text-2xs text-muted-foreground">{`${agent.config.provider} · ${agent.config.model}`}</div>
              <div className="text-2xs text-muted-foreground">
                <span className="font-medium text-foreground">{t('builder.preview.toolsLabel')} </span>
                <span>{summarizeAgentTools(agent.config.tools, locale)}</span>
              </div>
            </article>
          ))
        )}
      </TabsContent>

      <TabsContent value="changes" testId="builder-preview-panel-changes" className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1">
        <section className="space-y-1.5">
          <h4 className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">{t('builder.preview.proposed')}</h4>
          {changeSummary.length === 0 ? (
            <p className="text-xs text-muted-foreground">{t('builder.preview.noChanges')}</p>
          ) : (
            <ul {...part('card')} data-testid="builder-changes-summary" className="space-y-1 rounded-lg border border-border bg-card p-2.5 text-xs text-card-foreground">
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
          <h4 className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">{t('builder.preview.configDiff')}</h4>
          <pre {...part('code')} data-testid="builder-changes-json-diff" className="max-h-80 overflow-auto rounded-lg border border-border bg-muted p-3 font-mono text-2xs leading-relaxed text-foreground">
            {jsonDiff}
          </pre>
        </section>
      </TabsContent>
    </Tabs>
  );
}
