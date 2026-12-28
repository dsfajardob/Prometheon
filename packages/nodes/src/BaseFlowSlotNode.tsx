import type { ChangeEvent, MouseEvent, ReactElement } from 'react';
import { getOutputContractKind } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  FlowRoleSlot,
  HarnessOverview,
  SlotReadiness,
} from '@prometheon/contracts';
import { Badge, Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import type { Node, NodeProps } from '@xyflow/react';
import { AgentCard } from './AgentCard';
import { getOutputKindBadgeStyle, isAgentCliMissing } from './agentHelpers';
import { joinClassNames } from './classNames';

export type BaseFlowSlotNodeData = {
  readonly stepBadge: string;
  readonly slot: FlowRoleSlot;
  readonly assignedAgent?: AgentProfile | null | undefined;
  readonly availableAgents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly readiness?: SlotReadiness | null | undefined;
  readonly isLoopMember?: boolean | undefined;
  readonly disabled?: boolean | undefined;
  readonly onAssignAgent: (slotKey: string, agentId: AgentId | null) => void;
};

export type BaseFlowSlotFlowNode = Node<
  BaseFlowSlotNodeData,
  'base-flow-slot'
>;

export type BaseFlowTerminalKind = 'input' | 'output';

export type BaseFlowTerminalNodeData = {
  readonly terminalKind: BaseFlowTerminalKind;
  readonly title: string;
  readonly subtitle?: string | undefined;
  readonly detail?: string | undefined;
};

export type BaseFlowTerminalFlowNode = Node<
  BaseFlowTerminalNodeData,
  'base-flow-terminal'
>;

interface DisplayIssue {
  readonly key: string;
  readonly severity: 'error' | 'warning';
  readonly message: string;
}

function stopCanvasPropagation(event: MouseEvent<HTMLElement>): void {
  event.stopPropagation();
}

function formatAgentOptionLabel(
  agent: AgentProfile,
  slot: FlowRoleSlot,
  harnesses: readonly HarnessOverview[],
): string {
  const outputKind = getOutputContractKind(agent.output_contract);
  const requiredOutput = slot.required_output;
  const incompatible =
    requiredOutput !== undefined &&
    requiredOutput !== null &&
    outputKind !== requiredOutput;
  const cliMissing = isAgentCliMissing(agent, harnesses);

  const details: string[] = [outputKind];
  if (incompatible) {
    details.push(translate(getLocale(), 'nodes.slot.incompatibleShort', { kind: requiredOutput }));
  }
  if (cliMissing) {
    details.push(translate(getLocale(), 'agentsPage.notInstalled'));
  }

  return `${agent.name} (${details.join(' · ')})`;
}

export function BaseFlowSlotNode(
  props: NodeProps<BaseFlowSlotFlowNode>,
): ReactElement {
  const { id, data, selected } = props;
  const { t } = useI18n();
  const {
    stepBadge,
    slot,
    availableAgents,
    harnesses,
    readiness,
    isLoopMember = false,
    disabled = false,
    onAssignAgent,
  } = data;

  const assignedAgent: AgentProfile | null =
    data.assignedAgent !== undefined
      ? data.assignedAgent
      : readiness?.agent_id !== undefined && readiness.agent_id !== null
        ? (availableAgents.find((item) => item.id === readiness.agent_id) ??
          null)
        : null;

  const requiredOutput = slot.required_output ?? null;
  const requiredBadgeStyle =
    requiredOutput !== null ? getOutputKindBadgeStyle(requiredOutput) : null;

  const assignedOutputKind =
    assignedAgent !== null
      ? getOutputContractKind(assignedAgent.output_contract)
      : null;

  const hasIncompatibleOutput =
    assignedOutputKind !== null &&
    requiredOutput !== null &&
    assignedOutputKind !== requiredOutput;

  const hasCliMissing =
    assignedAgent !== null && isAgentCliMissing(assignedAgent, harnesses);

  const serverIssues = readiness?.issues ?? [];
  const displayIssues: DisplayIssue[] = [];
  let hasServerIncompatibleIssue = false;
  let hasServerCliIssue = false;

  for (let i = 0; i < serverIssues.length; i += 1) {
    const issue = serverIssues[i];
    if (issue === undefined) {
      continue;
    }
    if (issue.code === 'incompatible_output_contract') {
      hasServerIncompatibleIssue = true;
    }
    if (issue.code === 'provider_not_installed') {
      hasServerCliIssue = true;
    }
    displayIssues.push({
      key: `server-${issue.code}-${String(i)}`,
      severity: issue.code === 'provider_not_installed' ? 'warning' : 'error',
      message: issue.message,
    });
  }

  if (hasIncompatibleOutput && !hasServerIncompatibleIssue) {
    displayIssues.push({
      key: 'local-incompatible-output',
      severity: 'error',
      message: t('nodes.slot.incompatible', { produces: assignedOutputKind, kind: requiredOutput }),
    });
  }

  if (hasCliMissing && !hasServerCliIssue) {
    displayIssues.push({
      key: 'local-cli-missing',
      severity: 'warning',
      message: 'Assigned agent CLI is not installed on this host.',
    });
  }

  const hasBlockingError = displayIssues.some(
    (issue) => issue.severity === 'error',
  );
  const hasWarning =
    hasCliMissing ||
    displayIssues.some((issue) => issue.severity === 'warning');
  const isReady =
    assignedAgent !== null &&
    !hasBlockingError &&
    !hasWarning &&
    (readiness === undefined || readiness === null || readiness.valid);

  // State reads from the status badge and one issue line, not the outline.
  const borderClass = selected
    ? 'border-border ring-1 ring-primary/50'
    : 'border-border hover:border-border-strong';

  const selectValue = assignedAgent !== null ? assignedAgent.id : '';
  const assignedMissingFromList =
    assignedAgent !== null &&
    !availableAgents.some((candidate) => candidate.id === assignedAgent.id);

  const selectId = `base-flow-slot-picker-${slot.slot_key}`;

  function handleSelectChange(event: ChangeEvent<HTMLSelectElement>): void {
    const nextValue = event.currentTarget.value;
    onAssignAgent(slot.slot_key, nextValue.length > 0 ? nextValue : null);
  }

  return (
    <div
      {...part('node-card', {
        variant: 'standard',
        kind: 'agent',
        state: { selected, disabled },
        status: isReady ? 'done' : hasBlockingError ? 'failed' : hasWarning ? 'blocked' : 'idle',
      })}
      data-slot-key={slot.slot_key}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`base-flow-slot-${slot.slot_key}`}
      className={joinClassNames(
        'prometheon-node-card relative flex w-[310px] flex-col rounded-lg border bg-card text-card-foreground shadow-card transition-[border-color,box-shadow,background-color]',
        borderClass,
      )}
    >
      {/* Standard Left Target & Right Source Handles */}
      <Handle
        {...part('port', { variant: 'dot', kind: 'input' })}
        type="target"
        position={Position.Left}
        id="in"
        data-port-direction="Input"
        data-port-node-id={id}
        data-port-id="in"
        className="prometheon-port-handle !pointer-events-auto"
      />
      <Handle
        {...part('port', { variant: 'dot', kind: 'output' })}
        type="source"
        position={Position.Right}
        id="out"
        data-port-direction="Output"
        data-port-node-id={id}
        data-port-id="out"
        className="prometheon-port-handle !pointer-events-auto"
      />

      {/* Optional Loop Handles for Loop Members (e.g. Developer ⇄ QA Reviewer) */}
      {isLoopMember ? (
        <>
          <Handle
            {...part('port', { variant: 'dot', kind: 'input' })}
            type="target"
            position={Position.Top}
            id="loop-in"
            data-port-direction="Input"
            data-port-node-id={id}
            data-port-id="loop-in"
            data-port-feedback="true"
            className="prometheon-port-handle !pointer-events-auto"
          />
          <Handle
            {...part('port', { variant: 'dot', kind: 'output' })}
            type="source"
            position={Position.Bottom}
            id="loop-out"
            data-port-direction="Output"
            data-port-node-id={id}
            data-port-id="loop-out"
            data-port-feedback="true"
            className="prometheon-port-handle !pointer-events-auto"
          />
        </>
      ) : null}

      {/* Header */}
      <header className="flex flex-col gap-2 px-3.5 pt-3 pb-1">
        <div className="flex items-start justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span
              {...part('badge', { tone: isLoopMember ? 'accent' : 'neutral' })}
              data-testid={`base-flow-step-badge-${slot.slot_key}`}
              className={joinClassNames(
                'inline-flex h-6 min-w-6 shrink-0 items-center justify-center rounded-sm px-1.5 text-2xs font-semibold tabular-nums',
                isLoopMember
                  ? 'bg-status-accent/14 text-status-accent'
                  : 'bg-secondary text-secondary-foreground',
              )}
            >
              {stepBadge}
            </span>
            <div className="min-w-0">
              <h3 className="truncate text-sm font-semibold leading-5 tracking-tight text-card-foreground">
                {slot.label}
              </h3>
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            {isLoopMember ? (
              <Badge
                tone="accent"
                testId={`base-flow-loop-badge-${slot.slot_key}`}
              >
                <Icon name="repeat" className="h-2.5 w-2.5 shrink-0" aria-hidden="true" />
                <span>{t('glossary.loop.label')}</span>
              </Badge>
            ) : null}

            {isReady ? (
              <Badge
                tone="success"
                testId={`base-flow-ready-${slot.slot_key}`}
              >
                <Icon name="check-circle-2"
                  className="h-2.5 w-2.5 shrink-0"
                  aria-hidden="true"
                />
                <span>{t('nodes.slot.ready')}</span>
              </Badge>
            ) : hasBlockingError ? (
              <Badge
                tone="danger"
                testId={`base-flow-status-${slot.slot_key}`}
              >
                <Icon name="alert-circle"
                  className="h-2.5 w-2.5 shrink-0"
                  aria-hidden="true"
                />
                <span>{t('nodes.slot.invalid')}</span>
              </Badge>
            ) : hasWarning ? (
              <Badge
                tone="warning"
                testId={`base-flow-status-${slot.slot_key}`}
              >
                <Icon name="alert-triangle"
                  className="h-2.5 w-2.5 shrink-0"
                  aria-hidden="true"
                />
                <span>{t('nodes.slot.warning')}</span>
              </Badge>
            ) : (
              <Badge
                tone="neutral"
                testId={`base-flow-status-${slot.slot_key}`}
              >
                {slot.required ? 'Required' : 'Optional'}
              </Badge>
            )}
          </div>
        </div>

        <p className="text-2xs leading-4 text-muted-foreground">
          {slot.description}
        </p>

        <div className="flex flex-wrap items-center gap-1.5">
          {requiredBadgeStyle !== null && requiredOutput !== null ? (
            <span
              data-testid={`base-flow-required-output-${slot.slot_key}`}
              className={joinClassNames(
                'inline-flex items-center rounded-sm px-1.5 py-0.5 text-2xs font-medium leading-4 whitespace-nowrap',
                requiredBadgeStyle.className,
              )}
            >
              {`Requires: ${requiredOutput}`}
            </span>
          ) : (
            <span
              {...part('badge', { tone: 'neutral' })}
              data-testid={`base-flow-required-output-${slot.slot_key}`}
              className="inline-flex items-center rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium leading-4 text-secondary-foreground"
            >
              {t('nodes.slot.anyOutput')}
            </span>
          )}
        </div>
      </header>

      {/* Body: Inline Slot Picker + Embedded AgentCard + Readiness Issues */}
      <div className="flex flex-col gap-2.5 px-3.5 py-3">
        <div
          className="nodrag nopan flex flex-col gap-1"
          onMouseDown={stopCanvasPropagation}
        >
          <label
            htmlFor={selectId}
            className="text-xs font-medium text-muted-foreground"
          >
            {t('nodes.slot.assigned')}
          </label>
          <select
            {...part('field', { size: 'md', state: { disabled } })}
            id={selectId}
            data-testid={`base-flow-slot-select-${slot.slot_key}`}
            value={selectValue}
            disabled={disabled}
            onChange={handleSelectChange}
            onMouseDown={stopCanvasPropagation}
            className={joinClassNames(
              'nodrag nopan h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50',
            )}
          >
            <option value="">{t('nodes.slot.unassigned')}</option>
            {assignedMissingFromList && assignedAgent !== null ? (
              <option value={assignedAgent.id}>
                {formatAgentOptionLabel(assignedAgent, slot, harnesses)}
              </option>
            ) : null}
            {availableAgents.map((candidate) => (
              <option key={candidate.id} value={candidate.id}>
                {formatAgentOptionLabel(candidate, slot, harnesses)}
              </option>
            ))}
          </select>
        </div>

        {assignedAgent !== null ? (
          <AgentCard
            agent={assignedAgent}
            harnesses={harnesses}
            compact
            testId={`base-flow-slot-agent-card-${slot.slot_key}`}
          />
        ) : displayIssues.length === 0 ? (
          <p
            data-testid={`base-flow-slot-empty-${slot.slot_key}`}
            className="text-2xs leading-4 text-muted-foreground"
          >
            {t('nodes.slot.empty')}
          </p>
        ) : null}

        {displayIssues.length > 0 ? (
          <ul
            role="alert"
            data-testid={`base-flow-slot-issues-${slot.slot_key}`}
            className="space-y-1"
          >
            {displayIssues.map((issue) => (
              <li
                key={issue.key}
                className={joinClassNames(
                  'flex items-start gap-1.5 text-2xs leading-4',
                  issue.severity === 'error'
                    ? 'text-status-error'
                    : 'text-status-warning',
                )}
              >
                {issue.severity === 'error' ? (
                  <Icon name="alert-circle"
                    className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-error"
                    aria-hidden="true"
                  />
                ) : (
                  <Icon name="alert-triangle"
                    className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-warning"
                    aria-hidden="true"
                  />
                )}
                <span>{issue.message}</span>
              </li>
            ))}
          </ul>
        ) : null}
      </div>
    </div>
  );
}

export function BaseFlowTerminalNode(
  props: NodeProps<BaseFlowTerminalFlowNode>,
): ReactElement {
  const { id, data, selected } = props;
  const { t } = useI18n();
  const { terminalKind, title, subtitle, detail } = data;

  let badgeLabel: string;
  let accentIconClass: string;
  let accentBorderClass: string;
  let icon: ReactElement;

  switch (terminalKind) {
    case 'input':
      badgeLabel = t('nodes.slot.input');
      accentIconClass =
        'bg-status-running/14 text-status-running';
      accentBorderClass = selected
        ? 'border-border ring-1 ring-primary/50'
        : 'border-border hover:border-border-strong';
      icon = <Icon name="file-text" className="h-4 w-4" aria-hidden="true" />;
      break;
    case 'output':
      badgeLabel = t('outputEditor.title');
      accentIconClass =
        'bg-status-success/14 text-status-success';
      accentBorderClass = selected
        ? 'border-border ring-1 ring-primary/50'
        : 'border-border hover:border-border-strong';
      icon = <Icon name="folder-output" className="h-4 w-4" aria-hidden="true" />;
      break;
    default:
      return terminalKind satisfies never;
  }

  return (
    <div
      {...part('node-card', {
        variant: 'standard',
        kind: terminalKind === 'input' ? 'input' : 'end',
        state: { selected },
      })}
      data-terminal-kind={terminalKind}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`base-flow-terminal-${terminalKind}`}
      className={joinClassNames(
        'prometheon-node-card relative flex w-[220px] flex-col gap-2 rounded-lg border bg-card px-3.5 py-3 text-card-foreground shadow-card transition-[border-color,box-shadow,background-color]',
        accentBorderClass,
      )}
    >
      {terminalKind === 'output' ? (
        <Handle
          type="target"
          position={Position.Left}
          id="in"
          data-port-direction="Input"
          data-port-node-id={id}
          data-port-id="in"
          data-port-exit="true"
          className="prometheon-port-handle !pointer-events-auto"
        />
      ) : (
        <Handle
          type="source"
          position={Position.Right}
          id="out"
          data-port-direction="Output"
          data-port-node-id={id}
          data-port-id="out"
          className="prometheon-port-handle !pointer-events-auto"
        />
      )}

      <div className="flex items-start gap-2.5">
        <span
          aria-hidden="true"
          className={joinClassNames(
            'flex h-8 w-8 shrink-0 items-center justify-center rounded-md',
            accentIconClass,
          )}
        >
          {icon}
        </span>

        <div className="min-w-0 flex-1">
          <Badge tone={terminalKind === 'input' ? 'info' : 'success'}>
            {badgeLabel}
          </Badge>
          <h3 className="mt-1 text-xs font-semibold leading-4 tracking-tight text-card-foreground">
            {title}
          </h3>
          {subtitle !== undefined && subtitle.trim().length > 0 ? (
            <p className="mt-0.5 text-2xs leading-4 text-muted-foreground">
              {subtitle}
            </p>
          ) : null}
        </div>
      </div>

      {detail !== undefined && detail.trim().length > 0 ? (
        <p
          title={detail}
          className="truncate font-mono text-2xs text-muted-foreground"
        >
          {detail}
        </p>
      ) : null}
    </div>
  );
}
