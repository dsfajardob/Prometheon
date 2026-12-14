import type { ChangeEvent, MouseEvent, ReactElement } from 'react';
import { getOutputContractKind } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  DetectedProvider,
  FlowRoleSlot,
  SlotReadiness,
} from '@prometheon/contracts';
import { Badge } from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import type { Node, NodeProps } from '@xyflow/react';
import {
  CircleAlert,
  CircleCheck,
  FileText,
  FolderOutput,
  Repeat,
  TriangleAlert,
} from 'lucide-react';
import { AgentCard } from './AgentCard';
import { getOutputKindBadgeStyle, isAgentCliMissing } from './agentHelpers';
import { joinClassNames } from './classNames';

export type BaseFlowSlotNodeData = {
  readonly stepBadge: string;
  readonly slot: FlowRoleSlot;
  readonly assignedAgent?: AgentProfile | null | undefined;
  readonly availableAgents: readonly AgentProfile[];
  readonly providers: readonly DetectedProvider[];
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
  providers: readonly DetectedProvider[],
): string {
  const outputKind = getOutputContractKind(agent.output_contract);
  const requiredOutput = slot.required_output;
  const incompatible =
    requiredOutput !== undefined &&
    requiredOutput !== null &&
    outputKind !== requiredOutput;
  const cliMissing = isAgentCliMissing(agent, providers);

  const details: string[] = [outputKind];
  if (incompatible) {
    details.push(`incompatible — requires ${requiredOutput}`);
  }
  if (cliMissing) {
    details.push('CLI Missing');
  }

  return `${agent.name} (${details.join(' · ')})`;
}

export function BaseFlowSlotNode(
  props: NodeProps<BaseFlowSlotFlowNode>,
): ReactElement {
  const { id, data, selected } = props;
  const {
    stepBadge,
    slot,
    availableAgents,
    providers,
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
    assignedAgent !== null && isAgentCliMissing(assignedAgent, providers);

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
      message: `Incompatible output contract: produces ${assignedOutputKind}, but this slot requires ${requiredOutput}.`,
    });
  }

  if (hasCliMissing && !hasServerCliIssue) {
    displayIssues.push({
      key: 'local-cli-missing',
      severity: 'warning',
      message:
        'Assigned agent CLI is not installed on this host (CLI Missing).',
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

  const borderClass = selected
    ? 'border-primary'
    : hasBlockingError
      ? 'border-status-error/70'
      : hasWarning
        ? 'border-status-warning/70'
        : isReady
          ? 'border-status-success/55'
          : isLoopMember
            ? 'border-status-accent/50 hover:border-status-accent/75'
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
      data-slot-key={slot.slot_key}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`base-flow-slot-${slot.slot_key}`}
      className={joinClassNames(
        'prometheon-node-card relative flex w-[310px] flex-col rounded-xl border bg-card text-card-foreground transition-[border-color,box-shadow,background-color]',
        borderClass,
      )}
    >
      {/* Standard Left Target & Right Source Handles */}
      <Handle
        type="target"
        position={Position.Left}
        id="in"
        data-port-direction="Input"
        data-port-node-id={id}
        data-port-id="in"
        className="prometheon-port-handle !pointer-events-auto"
      />
      <Handle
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
      <header className="flex flex-col gap-2 border-b border-border px-3.5 py-2.5">
        <div className="flex items-start justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span
              data-testid={`base-flow-step-badge-${slot.slot_key}`}
              className={joinClassNames(
                'inline-flex h-6 min-w-6 shrink-0 items-center justify-center rounded-md border px-1.5 font-mono text-[11px] font-semibold tabular-nums',
                isLoopMember
                  ? 'border-status-accent/45 bg-status-accent/12 text-status-accent'
                  : 'border-status-running/45 bg-status-running/12 text-status-running',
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
                <Repeat className="h-2.5 w-2.5 shrink-0" aria-hidden="true" />
                <span>Loop</span>
              </Badge>
            ) : null}

            {isReady ? (
              <Badge
                tone="success"
                testId={`base-flow-ready-${slot.slot_key}`}
              >
                <CircleCheck
                  className="h-2.5 w-2.5 shrink-0"
                  aria-hidden="true"
                />
                <span>Ready</span>
              </Badge>
            ) : hasBlockingError ? (
              <Badge
                tone="danger"
                testId={`base-flow-status-${slot.slot_key}`}
              >
                <CircleAlert
                  className="h-2.5 w-2.5 shrink-0"
                  aria-hidden="true"
                />
                <span>Invalid</span>
              </Badge>
            ) : hasWarning ? (
              <Badge
                tone="warning"
                testId={`base-flow-status-${slot.slot_key}`}
              >
                <TriangleAlert
                  className="h-2.5 w-2.5 shrink-0"
                  aria-hidden="true"
                />
                <span>Warning</span>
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

        <p className="text-[11px] leading-4 text-muted-foreground">
          {slot.description}
        </p>

        <div className="flex flex-wrap items-center gap-1.5">
          {requiredBadgeStyle !== null && requiredOutput !== null ? (
            <span
              data-testid={`base-flow-required-output-${slot.slot_key}`}
              className={joinClassNames(
                'inline-flex items-center rounded-full border px-2 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap',
                requiredBadgeStyle.className,
              )}
            >
              {`Requires: ${requiredOutput}`}
            </span>
          ) : (
            <span
              data-testid={`base-flow-required-output-${slot.slot_key}`}
              className="inline-flex items-center rounded-full border border-border bg-secondary px-2 py-0.5 text-[11px] font-medium leading-4 text-secondary-foreground"
            >
              Any output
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
            className="text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
          >
            Assigned Agent
          </label>
          <select
            id={selectId}
            data-testid={`base-flow-slot-select-${slot.slot_key}`}
            value={selectValue}
            disabled={disabled}
            onChange={handleSelectChange}
            onMouseDown={stopCanvasPropagation}
            className={joinClassNames(
              'nodrag nopan h-8 w-full rounded-md border bg-muted px-2.5 text-xs text-foreground transition-colors focus:border-primary focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50',
              hasBlockingError
                ? 'border-status-error/70'
                : hasWarning
                  ? 'border-status-warning/70'
                  : 'border-input hover:border-border-strong',
            )}
          >
            <option value="">Unassigned — select an agent...</option>
            {assignedMissingFromList && assignedAgent !== null ? (
              <option value={assignedAgent.id}>
                {formatAgentOptionLabel(assignedAgent, slot, providers)}
              </option>
            ) : null}
            {availableAgents.map((candidate) => (
              <option key={candidate.id} value={candidate.id}>
                {formatAgentOptionLabel(candidate, slot, providers)}
              </option>
            ))}
          </select>
        </div>

        {assignedAgent !== null ? (
          <AgentCard
            agent={assignedAgent}
            providers={providers}
            compact
            testId={`base-flow-slot-agent-card-${slot.slot_key}`}
          />
        ) : (
          <div
            data-testid={`base-flow-slot-empty-${slot.slot_key}`}
            className="rounded-lg border border-dashed border-border bg-muted/60 px-3 py-2.5 text-center text-[11px] text-muted-foreground"
          >
            Select an agent above to bind this role slot.
          </div>
        )}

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
                  'flex items-start gap-1.5 rounded-md border px-2 py-1.5 text-[11px] leading-4',
                  issue.severity === 'error'
                    ? 'border-status-error/45 bg-status-error/12 text-status-error'
                    : 'border-status-warning/45 bg-status-warning/12 text-status-warning',
                )}
              >
                {issue.severity === 'error' ? (
                  <CircleAlert
                    className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-error"
                    aria-hidden="true"
                  />
                ) : (
                  <TriangleAlert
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
  const { terminalKind, title, subtitle, detail } = data;

  let badgeLabel: string;
  let accentIconClass: string;
  let accentBorderClass: string;
  let icon: ReactElement;

  switch (terminalKind) {
    case 'input':
      badgeLabel = 'Input';
      accentIconClass =
        'border-status-running/40 bg-status-running/12 text-status-running';
      accentBorderClass = selected
        ? 'border-primary'
        : 'border-status-running/40 hover:border-status-running/70';
      icon = <FileText className="h-4 w-4" aria-hidden="true" />;
      break;
    case 'output':
      badgeLabel = 'Output';
      accentIconClass =
        'border-status-success/40 bg-status-success/12 text-status-success';
      accentBorderClass = selected
        ? 'border-primary'
        : 'border-status-success/40 hover:border-status-success/70';
      icon = <FolderOutput className="h-4 w-4" aria-hidden="true" />;
      break;
    default:
      return terminalKind satisfies never;
  }

  return (
    <div
      data-terminal-kind={terminalKind}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`base-flow-terminal-${terminalKind}`}
      className={joinClassNames(
        'prometheon-node-card relative flex w-[220px] flex-col gap-2 rounded-xl border bg-card px-3.5 py-3 text-card-foreground transition-[border-color,box-shadow,background-color]',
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
            'flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border',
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
            <p className="mt-0.5 text-[11px] leading-4 text-muted-foreground">
              {subtitle}
            </p>
          ) : null}
        </div>
      </div>

      {detail !== undefined && detail.trim().length > 0 ? (
        <p className="truncate rounded border border-border bg-muted px-2 py-1 font-mono text-[10px] text-foreground">
          {detail}
        </p>
      ) : null}
    </div>
  );
}
