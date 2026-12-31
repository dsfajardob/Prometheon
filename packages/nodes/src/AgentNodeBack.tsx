import type { MouseEvent, ReactElement } from 'react';
import type { AgentProfile, FlowNode, HarnessOverview, NodeRunStatus, NodeRuntimeState, OutputContract, ToolPermissions } from '@prometheon/contracts';
import { flowNodeHarnessId } from '@prometheon/contracts';
import { IdenticonAvatar, agentAvatarSrc, formatNumber, part, useAgentAvatarUrls, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { multiAgentAvailability, multiAgentReaches } from './MultiAgentControl';

// The back of an agent node in the flow editor (UIFIX-FLIPED, decision 8): what matters about
// this node, read-only. Its agent, what runs it, the first lines of its task, what it hands on,
// its tools, its Multi-agent and sub-agents state and its last run in this flow. "Edit" turns the
// card back and lets the click go on to the node, which selects it and opens its panel.

export interface AgentNodeBackProps {
  readonly node: FlowNode;
  readonly agent: AgentProfile | undefined;
  /** The agent's name as the node knows it ("No agent chosen" when none). */
  readonly agentName: string;
  readonly agentId: string | null;
  /** `Claude Code · opus · high`; null without a CLI. */
  readonly cliLine: string | null;
  /** What it hands on (`idea · Text`). */
  readonly outSpec: string;
  /** Where its files go: the node's globs or an asset worker's path. */
  readonly outPlace: string | null;
  readonly harnesses: readonly HarnessOverview[];
  readonly runtime: NodeRuntimeState | undefined;
  readonly agents: readonly AgentProfile[];
  readonly onEdit: () => void;
}

const firstLines = (text: string): string => text.trim().split('\n').map((line) => line.trim()).filter((line) => line.length > 0).slice(0, 2).join(' ');

/** The task it runs with: its step's own task, else the node's, else its agent's. */
function nodeTask(node: FlowNode, agent: AgentProfile | undefined): string {
  const stepId = node.ui_meta?.turn_id ?? null;
  const forStep = stepId === null ? null : (node.ui_meta?.turn_tasks?.find((task) => task.turn_id === stepId)?.task_prompt ?? null);
  const own = 'Agent' in node.kind ? (node.kind.Agent.overrides?.main_prompt ?? null) : null;
  const agents = agent?.runtime.runtime_kind === 'cli_harness' ? agent.runtime.main_prompt : null;
  return [forStep, own, agents].find((text): text is string => text !== null && text.trim().length > 0) ?? '';
}

/** What the contract adds to the output's name: a check, the files or the kinds it expects. */
function contractDetail(contract: OutputContract | undefined): string | null {
  if (contract === undefined) return null;
  switch (contract.kind) {
    case 'code': return contract.check_command?.trim() || null;
    case 'text': return contract.expected_files.length > 0 ? contract.expected_files.join(', ') : null;
    case 'asset': return contract.accepted_mimes.length > 0 ? contract.accepted_mimes.join(', ') : null;
    case 'any':
    case 'data':
    case 'verdict':
    case 'cards':
      return null;
    default: return contract satisfies never;
  }
}

const TOOL_KEYS: readonly (readonly [keyof Omit<ToolPermissions, 'library_item_ids'>, MessageKey])[] = [
  ['read', 'agentCard.tool.read'], ['edit', 'agentCard.tool.edit'], ['shell', 'agentCard.tool.shell'], ['web', 'agentCard.tool.web'],
];

function statusKey(status: NodeRunStatus): MessageKey {
  switch (status) {
    case 'Pending': return 'status.pending';
    case 'Running': return 'status.running';
    case 'Succeeded': return 'status.succeeded';
    case 'Failed': return 'status.failed';
    case 'RolledBack': return 'status.rolledBack';
    case 'Skipped': return 'status.skipped';
    case 'Cancelled': return 'status.cancelled';
    default: return status satisfies never;
  }
}

/** The back is for reading: a click on it does not select the node, except Edit's. */
const keepClick = (event: MouseEvent): void => {
  if (event.target instanceof Element && event.target.closest('[data-node-back-edit]') !== null) return;
  event.stopPropagation();
};

/** One fact: its word and its value, on one line (the value whole in its title). */
function Fact(props: { readonly label: string; readonly value: string; readonly testId: string; readonly clamp?: boolean | undefined }): ReactElement {
  return (
    <>
      <dt className="text-muted-foreground">{props.label}</dt>
      <dd
        data-testid={props.testId}
        title={props.value}
        className={`min-w-0 text-card-foreground ${props.clamp === true ? 'line-clamp-2' : 'truncate'}`}
      >
        {props.value}
      </dd>
    </>
  );
}

export function AgentNodeBack(props: AgentNodeBackProps): ReactElement {
  const { node, agent, agentName, agentId, cliLine, outSpec, outPlace, harnesses, runtime, agents, onEdit } = props;
  const { t, locale } = useI18n();
  const avatarUrls = useAgentAvatarUrls();
  const id = node.id;
  const overrides = 'Agent' in node.kind ? (node.kind.Agent.overrides ?? null) : null;
  const patch = node.ui_meta?.override_patch ?? null;
  const cli = agent?.runtime.runtime_kind === 'cli_harness' ? agent.runtime : null;

  const task = firstLines(nodeTask(node, agent));
  const detail = outPlace ?? contractDetail(agent?.output_contract);

  const tools = overrides?.tools ?? patch?.tools ?? cli?.tools ?? null;
  const toolWords = tools === null ? [] : TOOL_KEYS.filter(([key]) => tools[key]).map(([, key]) => t(key));
  const items = tools?.library_item_ids.length ?? 0;
  const toolsText = tools === null
    ? null
    : [toolWords.length > 0 ? toolWords.join(', ') : t('agentCard.tool.none'), ...(items > 0 ? [t(items === 1 ? 'nodes.back.items.one' : 'nodes.back.items.other', { count: items })] : [])].join(' · ');

  const subAgents = overrides?.sub_agents ?? patch?.sub_agents ?? null;
  const availability = multiAgentAvailability(harnesses, flowNodeHarnessId(node, agents));
  const multiOn = (overrides?.multi_agent ?? patch?.multi_agent) === true && subAgents !== false;
  const multiText = availability.kind === 'unknown'
    ? null
    : !multiAgentReaches(node.ui_meta?.gate_role)
      ? t('nodes.back.notHere')
      : availability.kind === 'none'
        ? t('nodes.back.notOffered', { cli: availability.cli })
        : t(multiOn ? 'nodes.back.on' : 'nodes.back.off');
  const subText = t(subAgents === null ? 'nodes.back.cliDefault' : subAgents ? 'nodes.back.on' : 'nodes.back.off');

  const tokens = runtime === undefined ? 0 : Math.max(0, runtime.tokenUsage.input_tokens) + Math.max(0, runtime.tokenUsage.output_tokens);
  const lastRun = runtime === undefined
    ? null
    : [t(statusKey(runtime.status)), t('nodes.run.iter', { n: runtime.iteration }), ...(tokens > 0 ? [t('ui.tokens.total', { count: formatNumber(tokens, locale) })] : [])].join(' · ');
  const error = runtime?.error?.trim() ?? '';

  return (
    <section
      data-testid={`agent-node-back-${id}`}
      aria-label={t('nodes.back.label', { name: agentName })}
      onClick={keepClick}
      onDoubleClick={keepClick}
      className="min-w-0 cursor-auto select-text text-left text-2xs leading-4"
    >
      <div className="flex min-w-0 items-center gap-1.5">
        <IdenticonAvatar
          seed={agentId ?? agentName}
          name={agentName}
          avatarUrl={avatarUrls === null ? undefined : agentAvatarSrc(agent, avatarUrls)}
          size={14}
          className="shrink-0 rounded-full"
        />
        <span title={agentName} className="min-w-0 flex-1 truncate text-xs font-semibold tracking-tight text-card-foreground">{agentName}</span>
        <button
          type="button"
          {...part('button', { variant: 'link', size: 'xs' })}
          data-node-back-edit=""
          data-testid={`agent-node-back-edit-${id}`}
          title={t('nodes.back.editTitle', { name: agentName })}
          onClick={onEdit}
          className="nodrag shrink-0 cursor-pointer rounded-sm text-2xs font-medium text-primary underline-offset-2 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          {t('nodes.back.edit')}
        </button>
        {/* The turn button's corner. */}
        <span aria-hidden="true" className="w-5 shrink-0" />
      </div>
      {cliLine !== null ? (
        <p data-testid={`agent-node-back-cli-${id}`} title={cliLine} className="truncate font-mono text-muted-foreground">{cliLine}</p>
      ) : null}
      <dl className="mt-0.5 grid grid-cols-[auto_minmax(0,1fr)] gap-x-2 leading-3.5">
        <Fact label={t('nodes.back.task')} value={task.length > 0 ? task : t('nodes.back.noTask')} clamp testId={`agent-node-back-task-${id}`} />
        <Fact label={t('nodes.back.out')} value={detail !== null && detail.length > 0 ? `${outSpec} · ${detail}` : outSpec} testId={`agent-node-back-out-${id}`} />
        {toolsText !== null ? <Fact label={t('agentCard.tools')} value={toolsText} testId={`agent-node-back-tools-${id}`} /> : null}
        {multiText !== null ? <Fact label={t('nodes.multiAgent.label')} value={multiText} testId={`agent-node-back-multi-${id}`} /> : null}
        <Fact label={t('nodes.back.subAgents')} value={subText} testId={`agent-node-back-sub-${id}`} />
        {lastRun !== null ? <Fact label={t('nodes.back.lastRun')} value={lastRun} testId={`agent-node-back-run-${id}`} /> : null}
      </dl>
      {error.length > 0 ? (
        <p data-testid={`agent-node-back-error-${id}`} title={error} className="line-clamp-2 font-mono text-status-error">{error}</p>
      ) : null}
    </section>
  );
}
