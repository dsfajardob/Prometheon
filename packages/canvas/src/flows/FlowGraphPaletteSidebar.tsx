import { useEffect, useMemo, useRef, useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import { getFlowNodeAgentId, subflowTreeFindings } from '@prometheon/contracts';
import type {
  AgentCardMove,
  AgentLevelTier,
  AgentPerformanceCardPayload,
  AgentProfile,
  FlowId,
  FlowSummary,
  FlowTurnDef,
  NodeKindTag,
  OutputContract,
  OutputKind,
  ProjectId,
  SubflowRulesFlow,
} from '@prometheon/contracts';
import {
  createAgentCardsApiClient,
  turnRoundFlowEngine,
  useAgentCardsStore,
  useFlowGraphStore,
  usePluginsStore,
} from '@prometheon/domain';
import type { FlowApiClient } from '@prometheon/domain';
import { AgentPerformanceCardPreview, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Icon, cn, getLocale, part, translate, useDragLook, useI18n, useThemeSlot } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { FlowChoiceList } from './FromFlowsWizardModal';
import { groupPluginAgents } from './paletteHelpers';
import { formatSubflowTreeFinding } from './subflowProblemWords';

export const FLOW_PALETTE_MIME_TYPE: string =
  'application/prometheon-flow-palette';

export type FlowPaletteNodeKind = NodeKindTag | 'AutoGate';

export type FlowPaletteDropPayload =
  | {
      readonly type: 'agent';
      readonly agentId: string;
    }
  | {
      readonly type: 'node';
      readonly kind: FlowPaletteNodeKind;
    };

export interface FlowGraphPaletteSidebarProps {
  readonly rosterAgents: readonly AgentProfile[];
  readonly onAddNodeKind: (kind: FlowPaletteNodeKind) => void;
  readonly onAddAgent: (agent: AgentProfile) => void;
  readonly usedTurnCountByAgentId?: ReadonlyMap<string, number> | undefined;
  readonly apiBaseUrl?: string | undefined;
  readonly projectId?: ProjectId | undefined;
  /** Reads the saved flows; with `onAddSubFlow`, "Flow" asks which one and greys those that cannot go here. */
  readonly flowClient?: Pick<FlowApiClient, 'listFlows' | 'getFlow'> | undefined;
  /** The step a flow chosen there goes into: it decides what the flow must return. */
  readonly subflowStep?: Pick<FlowTurnDef, 'title' | 'output_kind'> | null | undefined;
  readonly onAddSubFlow?: ((flow: { readonly id: FlowId; readonly name: string }, outputKind: OutputKind) => void) | undefined;
}

/** The problems that keep a flow out of a new step here, the first said first; the others are fixed in the step's panel. */
const REFUSED_HERE: readonly string[] = ['subflow_self_cycle', 'subflow_cycle', 'subflow_max_depth', 'subflow_tree_too_large', 'subflow_output_mismatch'];

/**
 * Why `candidate` cannot run in a new step of `top` that needs `needs`, in the sentences of
 * `validateSubflowTree` (itself, a flow that leads back here, one that cannot return what the step
 * needs, too deep); `null` when it can. `flows` holds the saved flows by id.
 */
export function subflowPickReason(
  top: Pick<SubflowRulesFlow, 'flow_id' | 'name'>,
  candidate: FlowId,
  needs: OutputKind,
  flows: ReadonlyMap<FlowId, SubflowRulesFlow>,
): string | null {
  const probe: SubflowRulesFlow = { ...top, turns: [], agents: [], subflow_nodes: [{ node_id: 'picked', label: '', flow_id: candidate, output_kind: needs }] };
  const found = subflowTreeFindings(probe, (id) => flows.get(id));
  for (const code of REFUSED_HERE) {
    const hit = found.find((each) => each.code === code);
    if (hit !== undefined) return formatSubflowTreeFinding(hit);
  }
  return null;
}

type FlowPicker =
  | { readonly state: 'reading' | 'failed' }
  | { readonly state: 'ready'; readonly list: readonly FlowSummary[]; readonly flows: ReadonlyMap<FlowId, SubflowRulesFlow> };

const DEFAULT_SCALE_TIERS: readonly (Omit<AgentLevelTier, 'title'> & { readonly title: MessageKey })[] = [
  { level: 1, title: 'palette.level.rookie', min_runs: 0, max_runs: 4 },
  { level: 2, title: 'palette.level.regular', min_runs: 5, max_runs: 19 },
  { level: 3, title: 'palette.level.seasoned', min_runs: 20, max_runs: 49 },
  { level: 4, title: 'palette.level.veteran', min_runs: 50, max_runs: 99 },
  { level: 5, title: 'palette.level.anchor', min_runs: 100, max_runs: null },
];

function synthesizeOfflineAgentCard(
  agent: AgentProfile,
): AgentPerformanceCardPayload {
  const locale = getLocale();
  const moves: AgentCardMove[] = [];
  let providerLabel = translate(locale, 'palette.customProgram');
  let modelLabel: string | null = null;
  let effortLabel: string | null = null;

  if (agent.runtime.runtime_kind === 'cli_harness') {
    providerLabel = agent.runtime.provider;
    modelLabel =
      agent.runtime.model.trim().length > 0 ? agent.runtime.model.trim() : null;
    effortLabel =
      agent.runtime.effort !== undefined &&
      agent.runtime.effort !== null &&
      agent.runtime.effort.trim().length > 0
        ? agent.runtime.effort.trim()
        : null;
    const { tools } = agent.runtime;
    if (tools.read) moves.push({ id: 'read', label: translate(locale, 'palette.move.read'), kind: 'tool' });
    if (tools.edit) moves.push({ id: 'edit', label: translate(locale, 'palette.move.edit'), kind: 'tool' });
    if (tools.shell) moves.push({ id: 'shell', label: translate(locale, 'palette.move.shell'), kind: 'tool' });
    if (tools.web) moves.push({ id: 'web', label: translate(locale, 'palette.move.web'), kind: 'tool' });
    for (const itemId of tools.library_item_ids) {
      const trimmed = itemId.trim();
      if (trimmed.length > 0) {
        moves.push({ id: trimmed, label: trimmed, kind: 'library' });
      }
    }
  } else if (
    agent.runtime.recognized_framework !== undefined &&
    agent.runtime.recognized_framework !== null &&
    agent.runtime.recognized_framework.trim().length > 0
  ) {
    providerLabel = agent.runtime.recognized_framework.trim();
  }

  return {
    agent_id: agent.id,
    name: agent.name,
    role: agent.role,
    category: agent.ui_meta?.category ?? 'None',
    provider_label: providerLabel,
    model_label: modelLabel,
    effort_label: effortLabel,
    output_kind: resolveOutputKind(agent.output_contract),
    icon_glyph: agent.ui_meta?.icon_glyph ?? null,
    icon_color: agent.ui_meta?.icon_color ?? null,
    avatar_file: agent.ui_meta?.avatar_file ?? null,
    level_info: {
      level: 1,
      title: translate(locale, 'palette.level.rookie'),
      completed_real_runs: 0,
      next_level_at_runs: 5,
      scale_tiers: DEFAULT_SCALE_TIERS.map((tier) => ({ ...tier, title: translate(locale, tier.title) })),
    },
    record: {
      total_real_runs: 0,
      excluded_demo_runs: 0,
      threshold_met: false,
      min_runs_threshold: 5,
      success_rate_pct: null,
      median_duration_ms: null,
      median_total_tokens: null,
      median_cost_usd: null,
    },
    plan_health: {
      reported: false,
      window_label: null,
      remaining_percent: null,
      resets_at_label: null,
    },
    moves,
    fallback_models: [...(agent.ui_meta?.fallback_models ?? [])],
  };
}

interface PaletteNodeOption {
  readonly kind: FlowPaletteNodeKind;
  readonly label: MessageKey;
  readonly subtitle: MessageKey;
  readonly testId: string;
  readonly icon: ReactElement;
}

const PALETTE_NODE_OPTIONS: readonly PaletteNodeOption[] = [
  {
    kind: 'Input',
    label: 'inspector.kind.Input',
    subtitle: 'palette.sub.Input',
    testId: 'palette-add-input',
    icon: (
      <Icon name="file-input"
        className="h-3.5 w-3.5 text-status-running"
        aria-hidden="true"
      />
    ),
  },
  {
    kind: 'Agent',
    label: 'inspector.kind.Agent',
    subtitle: 'palette.sub.Agent',
    testId: 'palette-add-harness',
    icon: <Icon name="bot" className="h-3.5 w-3.5 text-primary" aria-hidden="true" />,
  },
  {
    kind: 'LoopController',
    label: 'inspector.kind.LoopController',
    subtitle: 'palette.sub.LoopController',
    testId: 'palette-add-loop',
    icon: (
      <Icon name="repeat"
        className="h-3.5 w-3.5 text-status-warning"
        aria-hidden="true"
      />
    ),
  },
  {
    kind: 'Router',
    label: 'inspector.kind.Router',
    subtitle: 'palette.sub.Router',
    testId: 'palette-add-router',
    icon: (
      <Icon name="git-fork"
        className="h-3.5 w-3.5 text-status-accent"
        aria-hidden="true"
      />
    ),
  },
  {
    kind: 'SubFlow',
    label: 'inspector.kind.SubFlow',
    subtitle: 'palette.sub.SubFlow',
    testId: 'palette-add-flow',
    icon: <Icon name="workflow" className="h-3.5 w-3.5 text-primary" aria-hidden="true" />,
  },
  {
    kind: 'AutoGate',
    label: 'palette.node.autoGate',
    subtitle: 'palette.sub.AutoGate',
    testId: 'palette-add-gate',
    icon: (
      <Icon name="diamond"
        className="h-3.5 w-3.5 text-muted-foreground"
        aria-hidden="true"
      />
    ),
  },
];

function resolveOutputKind(contract: OutputContract): OutputKind {
  switch (contract.kind) {
    case 'any':
      return 'Any';
    case 'text':
      return 'Text';
    case 'code':
      return 'Code';
    case 'data':
      return 'Data';
    case 'verdict':
      return 'Verdict';
    case 'asset':
      return 'Asset';
    case 'cards':
      return 'Cards';
    default: {
      const unreachable: never = contract;
      throw new Error(`Unsupported output contract: ${String(unreachable)}`);
    }
  }
}

function resolveAgentDotColor(iconColor: string | null | undefined): string {
  if (
    iconColor === undefined ||
    iconColor === null ||
    iconColor.trim().length === 0
  ) {
    return 'var(--muted-foreground)';
  }
  switch (iconColor.trim().toLowerCase()) {
    case 'rose':
    case 'pink':
      return 'var(--status-error)';
    case 'emerald':
    case 'green':
    case 'teal':
      return 'var(--status-success)';
    case 'sky':
    case 'cyan':
    case 'blue':
      return 'var(--status-running)';
    case 'indigo':
      return 'var(--primary)';
    case 'violet':
    case 'purple':
      return 'var(--status-accent)';
    case 'amber':
    case 'orange':
    case 'yellow':
      return 'var(--status-warning)';
    default:
      return 'var(--muted-foreground)';
  }
}

function setPaletteDragPayload(
  event: DragEvent<HTMLElement>,
  payload: FlowPaletteDropPayload,
): void {
  if (event.dataTransfer !== null) {
    event.dataTransfer.setData(FLOW_PALETTE_MIME_TYPE, JSON.stringify(payload));
    event.dataTransfer.effectAllowed = 'copy';
  }
}

export interface FlowPaletteState {
  readonly searchQuery: string;
  readonly setSearchQuery: (query: string) => void;
  readonly expandedCardAgentId: string | null;
  readonly setExpandedCardAgentId: (
    next: string | null | ((prev: string | null) => string | null),
  ) => void;
  readonly availableAgents: readonly AgentProfile[];
  readonly filteredAgents: readonly AgentProfile[];
  readonly cliHarnesses: readonly AgentProfile[];
  readonly roleAndCustomAgents: readonly AgentProfile[];
  readonly pluginGroups: ReturnType<typeof groupPluginAgents>;
  readonly activeTurnCountByAgentId: ReadonlyMap<string, number>;
  readonly cardsByAgentId: Readonly<Record<string, AgentPerformanceCardPayload>>;
  readonly picker: FlowPicker | null;
  readonly setPicker: (next: FlowPicker | null) => void;
  readonly openFlowPicker: (
    client: Pick<FlowApiClient, 'listFlows' | 'getFlow'>,
  ) => void;
  readonly topFlowId: FlowId;
  readonly topFlowName: string;
  readonly needs: OutputKind;
}

/** Shared state for the flow palette across column, drawer and floating layouts. */
export function useFlowPaletteState(
  props: Pick<
    FlowGraphPaletteSidebarProps,
    'rosterAgents' | 'usedTurnCountByAgentId' | 'apiBaseUrl' | 'projectId' | 'subflowStep'
  >,
): FlowPaletteState {
  const {
    rosterAgents,
    usedTurnCountByAgentId,
    apiBaseUrl,
    projectId,
    subflowStep,
  } = props;
  const [picker, setPicker] = useState<FlowPicker | null>(null);
  const topFlowId = useFlowGraphStore((state) => state.flowId);
  const topFlowName = useFlowGraphStore((state) => state.name);
  const needs: OutputKind = subflowStep?.output_kind ?? 'Any';
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [expandedCardAgentId, setExpandedCardAgentId] = useState<string | null>(
    null,
  );
  const loadedScopeRef = useRef<string | null>(null);
  const graphNodes = useFlowGraphStore((state) => state.nodes);
  const cardsByAgentId = useAgentCardsStore((state) => state.cardsByAgentId);
  const loadAgentCards = useAgentCardsStore((state) => state.loadAgentCards);
  const installedPlugins = usePluginsStore((state) => state.installed);

  useEffect(() => {
    const trimmedBase = apiBaseUrl?.trim() ?? '';
    if (trimmedBase.length === 0) {
      return;
    }
    const scopeKey = `${trimmedBase}|${projectId ?? ''}`;
    if (loadedScopeRef.current === scopeKey) {
      return;
    }
    loadedScopeRef.current = scopeKey;
    void loadAgentCards(
      createAgentCardsApiClient({ baseUrl: trimmedBase }),
      projectId,
    );
  }, [apiBaseUrl, projectId, loadAgentCards]);

  const derivedTurnCountByAgentId = useMemo<ReadonlyMap<string, number>>(() => {
    const turnsByAgentId = new Map<string, Set<string>>();
    for (const node of graphNodes) {
      if ('Start' in node.kind || 'End' in node.kind) {
        continue;
      }
      const agentId = getFlowNodeAgentId(node) ?? '';
      if (agentId.length === 0) {
        continue;
      }
      const turnKey =
        node.ui_meta?.turn_id !== undefined &&
        node.ui_meta.turn_id !== null &&
        node.ui_meta.turn_id.trim().length > 0
          ? node.ui_meta.turn_id.trim()
          : `__unassigned__:${node.id}`;
      let turnSet = turnsByAgentId.get(agentId);
      if (turnSet === undefined) {
        turnSet = new Set<string>();
        turnsByAgentId.set(agentId, turnSet);
      }
      turnSet.add(turnKey);
    }
    const counts = new Map<string, number>();
    for (const [agentId, turnSet] of turnsByAgentId.entries()) {
      counts.set(agentId, turnSet.size);
    }
    return counts;
  }, [graphNodes]);

  const activeTurnCountByAgentId =
    usedTurnCountByAgentId ?? derivedTurnCountByAgentId;

  const availableAgents = rosterAgents;

  const normalizedQuery = searchQuery.trim().toLowerCase();

  const filteredAgents = useMemo<readonly AgentProfile[]>(() => {
    if (normalizedQuery.length === 0) {
      return availableAgents;
    }
    return availableAgents.filter((agent) => {
      const runtimeText =
        agent.runtime.runtime_kind === 'cli_harness'
          ? `${agent.runtime.provider} ${agent.runtime.model}`
          : agent.runtime.source_path;
      return (
        agent.name.toLowerCase().includes(normalizedQuery) ||
        agent.role.toLowerCase().includes(normalizedQuery) ||
        runtimeText.toLowerCase().includes(normalizedQuery)
      );
    });
  }, [availableAgents, normalizedQuery]);

  // A plugin's agents are listed under the plugin's name, not with the shipped and user agents.
  const ownAgents = useMemo<readonly AgentProfile[]>(
    () => filteredAgents.filter((agent) => (agent.ui_meta?.source_plugin_id ?? null) === null),
    [filteredAgents],
  );

  const pluginGroups = useMemo(
    () => groupPluginAgents(filteredAgents, installedPlugins),
    [filteredAgents, installedPlugins],
  );

  const cliHarnesses = useMemo<readonly AgentProfile[]>(
    () => ownAgents.filter((agent) => agent.ui_meta?.category === 'Cli'),
    [ownAgents],
  );

  const roleAndCustomAgents = useMemo<readonly AgentProfile[]>(
    () => ownAgents.filter((agent) => agent.ui_meta?.category !== 'Cli'),
    [ownAgents],
  );

  // Each saved flow is read once per opening, to say which ones cannot run here and why.
  const openFlowPicker = (client: Pick<FlowApiClient, 'listFlows' | 'getFlow'>): void => {
    setPicker({ state: 'reading' });
    const read = async (): Promise<void> => {
      const list = (await client.listFlows()).filter((flow) => flow.archived_at_utc_ms == null);
      const files = await Promise.all(list.map(async (flow): Promise<SubflowRulesFlow | null> => {
        try { return turnRoundFlowEngine.extractConfigFile(await client.getFlow(flow.id)); } catch { return null; }
      }));
      const flows = new Map(files.flatMap((file): Array<[FlowId, SubflowRulesFlow]> => (file === null ? [] : [[file.flow_id, file]])));
      setPicker((open) => (open === null ? null : { state: 'ready', list, flows }));
    };
    read().catch(() => { setPicker((open) => (open === null ? null : { state: 'failed' })); });
  };

  return {
    searchQuery,
    setSearchQuery,
    expandedCardAgentId,
    setExpandedCardAgentId,
    availableAgents,
    filteredAgents,
    cliHarnesses,
    roleAndCustomAgents,
    pluginGroups,
    activeTurnCountByAgentId,
    cardsByAgentId,
    picker,
    setPicker,
    openFlowPicker,
    topFlowId,
    topFlowName,
    needs,
  };
}

export interface FlowPaletteNodesSectionProps {
  readonly layout: 'vertical' | 'horizontal';
  readonly onAddNodeKind: (kind: FlowPaletteNodeKind) => void;
  readonly flowClient?: Pick<FlowApiClient, 'listFlows' | 'getFlow'> | undefined;
  readonly onAddSubFlow?: FlowGraphPaletteSidebarProps['onAddSubFlow'];
  readonly openFlowPicker: FlowPaletteState['openFlowPicker'];
  readonly hideHeader?: boolean | undefined;
}

function PaletteNodeItem(props: {
  readonly option: PaletteNodeOption;
  readonly isHorizontal: boolean;
  readonly flowClient: FlowGraphPaletteSidebarProps['flowClient'];
  readonly onAddSubFlow: FlowGraphPaletteSidebarProps['onAddSubFlow'];
  readonly openFlowPicker: FlowPaletteState['openFlowPicker'];
  readonly onAddNodeKind: FlowGraphPaletteSidebarProps['onAddNodeKind'];
}): ReactElement {
  const { option, isHorizontal, flowClient, onAddSubFlow, openFlowPicker, onAddNodeKind } = props;
  const { t } = useI18n();
  const dragLook = useDragLook<HTMLButtonElement>();
  return (
    <button
      {...part('row', { state: dragLook.dragState })}
      type="button"
      draggable
      data-testid={option.testId}
      onDragStart={(event): void => {
        setPaletteDragPayload(event, {
          type: 'node',
          kind: option.kind,
        });
        dragLook.onDragStart(event);
      }}
      onDragEnd={dragLook.onDragEnd}
      onClick={(): void => {
        if (option.kind === 'SubFlow' && flowClient !== undefined && onAddSubFlow !== undefined) openFlowPicker(flowClient);
        else onAddNodeKind(option.kind);
      }}
      className={cn(
        'group flex cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
        isHorizontal ? 'w-auto shrink-0 border border-border/60' : 'w-full',
      )}
    >
      <div className="flex min-w-0 items-center gap-2">
        {option.icon}
        <div className="min-w-0">
          <div className="truncate text-xs font-medium text-sidebar-foreground">
            {t(option.label)}
          </div>
          {!isHorizontal ? (
            <div className="truncate text-3xs text-muted-foreground">
              {t(option.subtitle)}
            </div>
          ) : null}
        </div>
      </div>
      <Icon name="plus"
        className="h-3 w-3 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100"
        aria-hidden="true"
      />
    </button>
  );
}

export function FlowPaletteNodesSection(
  props: FlowPaletteNodesSectionProps,
): ReactElement {
  const {
    layout,
    onAddNodeKind,
    flowClient,
    onAddSubFlow,
    openFlowPicker,
    hideHeader = false,
  } = props;
  const { t } = useI18n();
  const isHorizontal = layout === 'horizontal';

  return (
    <section
      aria-label={t('palette.nodesAria')}
      className={cn(isHorizontal ? 'flex shrink-0 flex-col gap-1' : 'space-y-1')}
    >
      {!hideHeader ? (
        <div className="flex items-center justify-between px-2">
          <h2 className="text-xs font-medium text-muted-foreground">{t('palette.nodes')}</h2>
          <span className="text-2xs text-muted-foreground/70">
            {t('palette.dragOrClick')}
          </span>
        </div>
      ) : null}

      <div
        className={cn(
          isHorizontal ? 'flex items-stretch gap-1' : 'space-y-0.5',
        )}
      >
        {PALETTE_NODE_OPTIONS.map((option) => (
          <PaletteNodeItem
            key={option.kind}
            option={option}
            isHorizontal={isHorizontal}
            flowClient={flowClient}
            onAddSubFlow={onAddSubFlow}
            openFlowPicker={openFlowPicker}
            onAddNodeKind={onAddNodeKind}
          />
        ))}
      </div>
    </section>
  );
}

export interface FlowPaletteAgentsSearchProps {
  readonly searchQuery: string;
  readonly setSearchQuery: (query: string) => void;
  readonly className?: string | undefined;
}

export function FlowPaletteAgentsSearch(
  props: FlowPaletteAgentsSearchProps,
): ReactElement {
  const { searchQuery, setSearchQuery, className } = props;
  const { t } = useI18n();
  return (
    <div className={cn('relative flex items-center', className)}>
      <Icon name="search"
        className="pointer-events-none absolute left-2 h-3.5 w-3.5 text-muted-foreground"
        aria-hidden="true"
      />
      <input
        {...part('field', { size: 'sm' })}
        type="text"
        aria-label={t('palette.searchAria')}
        data-testid="palette-agent-search"
        value={searchQuery}
        onChange={(event): void => {
          setSearchQuery(event.target.value);
        }}
        placeholder={t('palette.filter')}
        className="h-7 w-full rounded-md border border-transparent bg-transparent pr-2 pl-7 text-xs text-sidebar-foreground placeholder:text-muted-foreground transition-colors hover:bg-accent/60 focus:border-ring focus:bg-field focus:ring-2 focus:ring-ring/25 focus:outline-none"
      />
    </div>
  );
}

export interface FlowPaletteAgentsSectionProps {
  readonly layout: 'vertical' | 'horizontal';
  readonly state: FlowPaletteState;
  readonly onAddAgent: (agent: AgentProfile) => void;
  readonly hideHeader?: boolean | undefined;
  readonly hideSearch?: boolean | undefined;
}

function PaletteAgentRow(props: {
  readonly agent: AgentProfile;
  readonly isHorizontal: boolean;
  readonly usedTurnCount: number;
  readonly isCardOpen: boolean;
  readonly cardPayload: AgentPerformanceCardPayload;
  readonly onToggleCard: () => void;
  readonly onAddAgent: (agent: AgentProfile) => void;
}): ReactElement {
  const { agent, isHorizontal, usedTurnCount, isCardOpen, cardPayload, onToggleCard, onAddAgent } = props;
  const { t } = useI18n();
  const dragLook = useDragLook<HTMLDivElement>();
  const outputKind = resolveOutputKind(agent.output_contract);
  const dotColor = resolveAgentDotColor(agent.ui_meta?.icon_color);
  const runtimeSummary =
    agent.runtime.runtime_kind === 'cli_harness'
      ? `${agent.runtime.provider} · ${agent.runtime.model}`
      : agent.runtime.source_path;

  return (
    <div
      className={cn('space-y-1', isHorizontal ? 'w-52 shrink-0' : null)}
    >
      <div
        {...part('row', { state: dragLook.dragState })}
        data-testid={`palette-drag-agent-${agent.id}`}
        draggable
        onDragStart={(event): void => {
          setPaletteDragPayload(event, { type: 'agent', agentId: agent.id });
          dragLook.onDragStart(event);
        }}
        onDragEnd={dragLook.onDragEnd}
        className={cn(
          'group flex cursor-grab items-center justify-between gap-1.5 rounded-md px-2 py-1.5 transition-colors hover:bg-accent active:cursor-grabbing',
          isHorizontal ? 'border border-border/60' : null,
        )}
      >
        <div className="flex min-w-0 flex-1 items-start gap-2">
          <span
            aria-hidden="true"
            style={{ backgroundColor: dotColor }}
            className="mt-1.5 h-1.5 w-1.5 shrink-0 rounded-full"
          />
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-1.5">
              <span className="truncate text-xs font-medium text-sidebar-foreground">
                {agent.name}
              </span>
              <span className="shrink-0 font-mono text-3xs text-muted-foreground">
                {outputKind}
              </span>
            </div>
            <div className="flex items-center justify-between gap-1.5">
              <p
                title={runtimeSummary}
                className="min-w-0 truncate font-mono text-3xs text-muted-foreground/85"
              >
                {runtimeSummary}
              </p>
              {usedTurnCount > 0 ? (
                <span
                  data-testid={`palette-agent-turns-${agent.id}`}
                  className="shrink-0 text-3xs tabular-nums text-muted-foreground"
                >
                  {usedTurnCount === 1
                    ? t('palette.inSteps.one', { n: usedTurnCount })
                    : t('palette.inSteps.other', { n: usedTurnCount })}
                </span>
              ) : null}
            </div>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm', state: { pressed: isCardOpen } })}
            type="button"
            data-testid={`palette-agent-card-toggle-${agent.id}`}
            aria-label={t('palette.previewAria', { name: agent.name })}
            aria-expanded={isCardOpen}
            title={t('palette.preview', { name: agent.name })}
            onClick={(event): void => {
              event.stopPropagation();
              onToggleCard();
            }}
            className={`inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground transition-[opacity,background-color,color] hover:bg-card hover:text-foreground focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${isCardOpen ? 'opacity-100 bg-card text-foreground' : 'opacity-0 group-hover:opacity-100'}`}
          >
            <Icon name="info" className="h-3 w-3" aria-hidden="true" />
          </button>

          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            type="button"
            data-testid={`palette-click-agent-${agent.id}`}
            aria-label={t('palette.add', { name: agent.name })}
            title={t('palette.add', { name: agent.name })}
            onClick={(): void => {
              onAddAgent(agent);
            }}
            className="inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground opacity-0 transition-[opacity,background-color,color] group-hover:opacity-100 hover:bg-card hover:text-foreground focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <Icon name="plus" className="h-3 w-3" aria-hidden="true" />
          </button>
        </div>
      </div>

      {isCardOpen ? (
        <div className="px-1 pb-1">
          <AgentPerformanceCardPreview
            card={cardPayload}
            compact
            {...(agent.runtime.runtime_kind === 'cli_harness'
              ? {
                  systemPromptPreview: agent.runtime.system_prompt,
                  mainPromptPreview: agent.runtime.main_prompt,
                }
              : {})}
            testId={`palette-agent-card-${agent.id}`}
          />
        </div>
      ) : null}
    </div>
  );
}

export function FlowPaletteAgentsSection(
  props: FlowPaletteAgentsSectionProps,
): ReactElement {
  const { layout, state, onAddAgent, hideHeader = false, hideSearch = false } = props;
  const { t } = useI18n();
  const isHorizontal = layout === 'horizontal';
  const {
    searchQuery,
    setSearchQuery,
    expandedCardAgentId,
    setExpandedCardAgentId,
    availableAgents,
    filteredAgents,
    cliHarnesses,
    roleAndCustomAgents,
    pluginGroups,
    activeTurnCountByAgentId,
    cardsByAgentId,
  } = state;

  const renderAgentRow = (agent: AgentProfile): ReactElement => (
    <PaletteAgentRow
      key={agent.id}
      agent={agent}
      isHorizontal={isHorizontal}
      usedTurnCount={activeTurnCountByAgentId.get(agent.id) ?? 0}
      isCardOpen={expandedCardAgentId === agent.id}
      cardPayload={cardsByAgentId[agent.id] ?? synthesizeOfflineAgentCard(agent)}
      onToggleCard={(): void => {
        setExpandedCardAgentId((prev) => (prev === agent.id ? null : agent.id));
      }}
      onAddAgent={onAddAgent}
    />
  );

  return (
    <section
      aria-label={t('palette.agentsAria')}
      className={cn(
        isHorizontal ? 'flex min-w-0 flex-1 flex-col gap-1' : 'flex min-h-0 flex-1 flex-col space-y-1.5',
      )}
    >
      {!hideHeader ? (
        <div className="flex items-baseline gap-2 px-2">
          <h2 className="text-xs font-medium text-muted-foreground">{t('palette.agents')}</h2>
          <span className="text-2xs tabular-nums text-muted-foreground/70">
            {String(availableAgents.length)}
          </span>
        </div>
      ) : null}

      {!hideSearch ? (
        <FlowPaletteAgentsSearch
          searchQuery={searchQuery}
          setSearchQuery={setSearchQuery}
        />
      ) : null}

      <div
        className={cn(
          isHorizontal ? 'flex items-start gap-3 overflow-x-auto pb-1' : 'space-y-2 pb-2',
        )}
      >
        {cliHarnesses.length > 0 ? (
          <div className={cn(isHorizontal ? 'flex shrink-0 flex-col gap-1' : 'space-y-0.5')}>
            <div className="px-2 pt-1 text-2xs text-muted-foreground/80">
              {t('palette.cliHarnesses')}
            </div>
            <div className={cn(isHorizontal ? 'flex items-start gap-1.5' : undefined)}>
              {cliHarnesses.map((agent) => renderAgentRow(agent))}
            </div>
          </div>
        ) : null}

        {roleAndCustomAgents.length > 0 ? (
          <div className={cn(isHorizontal ? 'flex shrink-0 flex-col gap-1' : 'space-y-0.5')}>
            <div className="px-2 pt-1 text-2xs text-muted-foreground/80">
              {t('palette.roleAgents')}
            </div>
            <div className={cn(isHorizontal ? 'flex items-start gap-1.5' : undefined)}>
              {roleAndCustomAgents.map((agent) => renderAgentRow(agent))}
            </div>
          </div>
        ) : null}

        {pluginGroups.map((group) => (
          <div
            key={group.pluginId}
            data-testid={`palette-plugin-group-${group.pluginId}`}
            className={cn(isHorizontal ? 'flex shrink-0 flex-col gap-1' : 'space-y-0.5')}
          >
            <div className="truncate px-2 pt-1 text-2xs text-muted-foreground/80">
              {group.title}
            </div>
            <div className={cn(isHorizontal ? 'flex items-start gap-1.5' : undefined)}>
              {group.agents.map((agent) => renderAgentRow(agent))}
            </div>
          </div>
        ))}

        {filteredAgents.length === 0 ? (
          <p className="px-2 py-2 text-mid text-muted-foreground">
            {availableAgents.length === 0
              ? t('palette.noAgents')
              : t('palette.noMatch', { query: searchQuery.trim() })}
          </p>
        ) : null}
      </div>
    </section>
  );
}

export interface FlowPaletteFlowPickerDialogProps {
  readonly state: FlowPaletteState;
  readonly subflowStep: FlowGraphPaletteSidebarProps['subflowStep'];
  readonly onAddSubFlow: FlowGraphPaletteSidebarProps['onAddSubFlow'];
}

export function FlowPaletteFlowPickerDialog(
  props: FlowPaletteFlowPickerDialogProps,
): ReactElement {
  const { state, subflowStep, onAddSubFlow } = props;
  const { t } = useI18n();
  const { picker, setPicker, topFlowId, topFlowName, needs } = state;

  return (
    <Dialog open={picker !== null} onOpenChange={(open): void => { if (!open) setPicker(null); }}>
      <DialogContent testId="palette-flow-picker">
        <DialogHeader>
          <DialogTitle>{t('palette.whichFlow')}</DialogTitle>
          <DialogDescription>
            {subflowStep != null ? t('palette.runsInside', { step: subflowStep.title }) : t('palette.runsHere')}
          </DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-col px-5 py-4">
          {picker?.state === 'ready' ? (
            <FlowChoiceList
              testId="palette-flow-choice"
              choices={picker.list.map((flow) => ({
                id: flow.id,
                name: flow.name.trim() || flow.id,
                reason: subflowPickReason({ flow_id: topFlowId, name: topFlowName }, flow.id, needs, picker.flows),
              }))}
              onChoose={(id): void => {
                const flow = picker.list.find((each) => each.id === id);
                setPicker(null);
                if (flow !== undefined) onAddSubFlow?.({ id: flow.id, name: flow.name.trim() || flow.id }, needs);
              }}
            />
          ) : (
            <p className="text-xs text-muted-foreground">{picker?.state === 'failed' ? t('palette.flowsFailed') : t('palette.flowsReading')}</p>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

export function FlowGraphPaletteSidebar(
  props: FlowGraphPaletteSidebarProps,
): ReactElement {
  const {
    onAddNodeKind,
    onAddAgent,
    flowClient,
    subflowStep,
    onAddSubFlow,
  } = props;
  const { t } = useI18n();
  const paletteSide = useThemeSlot('palette.side');
  const state = useFlowPaletteState(props);

  return (
    <aside
      {...part('panel')}
      data-testid="flow-graph-palette-sidebar"
      data-side={paletteSide}
      aria-label={t('palette.aria')}
      className={cn(
        'prometheon-sidebar-scroll flex h-full w-56 shrink-0 flex-col gap-5 overflow-y-auto border-sidebar-border bg-sidebar px-2 pt-3 pb-2 text-sidebar-foreground',
        paletteSide === 'right' ? 'order-5 border-l' : 'order-1 border-r',
      )}
    >
      <FlowPaletteNodesSection
        layout="vertical"
        onAddNodeKind={onAddNodeKind}
        flowClient={flowClient}
        onAddSubFlow={onAddSubFlow}
        openFlowPicker={state.openFlowPicker}
      />

      <FlowPaletteAgentsSection
        layout="vertical"
        state={state}
        onAddAgent={onAddAgent}
      />

      <FlowPaletteFlowPickerDialog
        state={state}
        subflowStep={subflowStep}
        onAddSubFlow={onAddSubFlow}
      />
    </aside>
  );
}
