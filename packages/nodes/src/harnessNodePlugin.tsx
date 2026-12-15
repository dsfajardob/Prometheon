import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  createDefaultPortsForKind,
  getFlowNodeAgentId,
  getOutputContractKind,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentOverride,
  AgentProfile,
  FlowGateRole,
  FlowNode,
  FlowNodeUiMeta,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  NodeRuntimeState,
  OutputKind,
  PortSchema,
} from '@prometheon/contracts';
import { NodeStatusBadge } from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import { ArrowLeftRight, Play, Terminal, User } from 'lucide-react';
import { getOutputKindBadgeStyle } from './agentHelpers';
import { joinClassNames } from './classNames';
import { NodeCardShell } from './NodeCardShell';

const HARNESS_ACCENT_CLASS: string =
  'border-status-running/35 bg-status-running/12 text-status-running';

const EDITOR_INPUT_CLASS: string =
  'w-full rounded-md border border-input bg-muted px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring';

const EDITOR_MONO_TEXTAREA_CLASS: string =
  'w-full rounded-md border border-input bg-muted px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring';

interface ResolvedCardAgent {
  readonly status: 'resolved' | 'unassigned' | 'unknown';
  readonly agentId: AgentId | null;
  readonly name: string;
  readonly role: string;
  readonly outputKind: OutputKind;
}

function resolveCardAgent(
  node: FlowNode,
  rosterAgents: readonly AgentProfile[] | undefined,
): ResolvedCardAgent {
  const agentId = getFlowNodeAgentId(node);
  if (agentId === null) {
    return { status: 'unassigned', agentId: null, name: 'No agent chosen', role: 'Agent', outputKind: 'Any' };
  }
  const matched = rosterAgents?.find((entry) => entry.id === agentId);
  if (matched === undefined) {
    return { status: 'unknown', agentId, name: 'Unknown agent', role: agentId, outputKind: 'Any' };
  }
  return {
    status: 'resolved',
    agentId: matched.id,
    name: matched.name,
    role: matched.role,
    outputKind: getOutputContractKind(matched.output_contract),
  };
}

function parseGateRole(raw: string): FlowGateRole | null {
  switch (raw) {
    case 'AutoDecision':
    case 'LoopRouter':
    case 'HumanReview':
      return raw;
    default:
      return null;
  }
}

function truncatePrompt(prompt: string, maxLength: number): string {
  const normalized = prompt.replace(/\s+/g, ' ').trim();
  if (normalized.length === 0) {
    return '';
  }
  if (normalized.length <= maxLength) {
    return normalized;
  }
  return `${normalized.slice(0, Math.max(0, maxLength - 1))}…`;
}

function parseGlobList(text: string): string[] {
  return text
    .split(/[\r\n,]+/)
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0);
}

function stringArraysEqual(
  left: readonly string[],
  right: readonly string[],
): boolean {
  if (left.length !== right.length) {
    return false;
  }
  return left.every((value, index) => value === right[index]);
}

function applyStepTaskOverride(
  existing: AgentOverride | null | undefined,
  nextMainPrompt: string,
): AgentOverride | null {
  const next: AgentOverride = {
    ...(existing ?? {}),
    main_prompt: nextMainPrompt.length > 0 ? nextMainPrompt : null,
  };
  const hasAny = Object.values(next).some(
    (entry) => entry !== undefined && entry !== null,
  );
  return hasAny ? next : null;
}

interface GateVariantCardProps {
  readonly node: FlowNode;
  readonly gateRole: FlowGateRole;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSchema[];
  readonly outputs: readonly PortSchema[];
  readonly resolvedAgent: ResolvedCardAgent;
  readonly turnId: string;
}

function renderGateHandles(
  nodeId: NodeId,
  side: 'in' | 'out',
  ports: readonly PortSchema[],
  topClass: string,
): ReactElement | null {
  if (ports.length === 0) {
    return null;
  }
  const isInput = side === 'in';
  return (
    <div
      className={joinClassNames(
        'pointer-events-none absolute z-10 flex -translate-y-1/2 flex-col gap-0.5',
        topClass,
        isInput ? 'left-0' : 'right-0',
      )}
    >
      {ports.map((port) => {
        const portTitle = `${port.label} (${port.data_type})`;
        return (
          <div
            key={port.id}
            data-testid={
              isInput ? `port-row-in-${port.id}` : `port-row-out-${port.id}`
            }
            className="relative flex h-3.5 w-3.5 items-center justify-center"
          >
            <Handle
              type={isInput ? 'target' : 'source'}
              position={isInput ? Position.Left : Position.Right}
              id={port.id}
              title={portTitle}
              data-port-type={port.data_type}
              data-port-direction={isInput ? 'Input' : 'Output'}
              data-port-node-id={nodeId}
              data-port-id={port.id}
              {...(port.is_loop_feedback ? { 'data-port-feedback': 'true' } : {})}
              className="prometheon-port-handle !pointer-events-auto"
            />
            <span className="sr-only">{portTitle}</span>
          </div>
        );
      })}
    </div>
  );
}

function GateVariantCard(props: GateVariantCardProps): ReactElement {
  const {
    node,
    gateRole,
    selected,
    runtime,
    inputs,
    outputs,
    resolvedAgent,
    turnId,
  } = props;
  const outputStyle = getOutputKindBadgeStyle(resolvedAgent.outputKind);
  const trimmedAgentId = resolvedAgent.agentId ?? '';

  let wrapperClass: string;
  let handleTopClass: string;
  let gateContent: ReactElement;

  switch (gateRole) {
    case 'AutoDecision': {
      const displayLabel =
        node.label.trim().length > 0 ? node.label : 'select cards · auto';
      wrapperClass = 'w-[132px] flex flex-col items-center gap-1.5';
      handleTopClass = 'top-[20px]';
      gateContent = (
        <div className="flex w-full flex-col items-center gap-1.5 text-center">
          <div className="flex h-[40px] w-full items-center justify-center">
            <span
              aria-hidden="true"
              data-selected={selected ? 'true' : 'false'}
              className={joinClassNames(
                'prometheon-node-card flex h-[34px] w-[34px] rotate-45 items-center justify-center rounded-md border bg-card transition-[border-color,box-shadow,background-color]',
                selected
                  ? 'border-primary'
                  : runtime?.status === 'Succeeded'
                    ? 'border-status-success/55'
                    : runtime?.status === 'Running'
                      ? 'border-status-running'
                      : runtime?.status === 'RolledBack'
                        ? 'border-status-warning/60'
                        : runtime?.status === 'Failed'
                          ? 'border-status-error/65'
                          : 'border-border hover:border-border-strong',
              )}
            >
              <span
                className={joinClassNames(
                  '-rotate-45 text-[10px] leading-none',
                  runtime?.status === 'Succeeded'
                    ? 'text-status-success'
                    : 'text-muted-foreground',
                )}
              >
                {runtime?.status === 'Succeeded' ? '✓' : ''}
              </span>
            </span>
          </div>
          <span
            title={displayLabel}
            className="max-w-full truncate text-[10px] font-medium leading-tight text-muted-foreground"
          >
            {displayLabel}
          </span>
          <span data-testid="agent-node-gate-badge" className="sr-only">
            ◇ auto
          </span>
        </div>
      );
      break;
    }
    case 'LoopRouter': {
      const displayLabel =
        node.label.trim().length > 0 ? node.label : 'Router';
      wrapperClass = joinClassNames(
        'prometheon-node-card w-[124px] rounded-lg border bg-card px-2.5 py-1.5 text-card-foreground transition-[border-color,box-shadow,background-color]',
        selected ? 'border-primary' : 'border-border hover:border-border-strong',
      );
      handleTopClass = 'top-1/2';
      gateContent = (
        <div className="flex min-w-0 items-center justify-center gap-1.5">
          <ArrowLeftRight
            className="h-3 w-3 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <Play
            className="h-2.5 w-2.5 shrink-0 text-card-foreground"
            aria-hidden="true"
          />
          <span
            data-testid="agent-node-gate-badge"
            className="truncate text-[11px] font-semibold leading-4 text-card-foreground"
          >
            <span className="sr-only">⇄ ▷ </span>
            {displayLabel}
          </span>
        </div>
      );
      break;
    }
    case 'HumanReview': {
      const displayLabel =
        node.label.trim().length > 0 ? node.label : 'You · auto';
      const sublineText =
        resolvedAgent.status === 'unknown'
          ? `Unknown agent · ${resolvedAgent.agentId}`
          : displayLabel === 'You · auto'
            ? 'Human review gate'
            : 'You · auto';
      wrapperClass = joinClassNames(
        'prometheon-node-card w-[184px] rounded-lg border bg-card px-3 py-2 text-card-foreground transition-[border-color,box-shadow,background-color]',
        selected
          ? 'border-primary'
          : 'border-status-warning/45 hover:border-status-warning/70',
      );
      handleTopClass = 'top-1/2';
      gateContent = (
        <div className="space-y-0.5">
          <div className="flex min-w-0 items-center justify-between gap-1.5">
            <div className="flex min-w-0 items-center gap-1.5">
              <span
                aria-hidden="true"
                className="flex h-4 w-4 shrink-0 items-center justify-center rounded bg-status-warning/12 text-status-warning"
              >
                <User className="h-3 w-3" aria-hidden="true" />
              </span>
              <span
                data-testid="agent-node-gate-badge"
                className="truncate text-xs font-medium leading-4 text-card-foreground"
              >
                {displayLabel}
                {displayLabel !== 'You · auto' ? (
                  <span className="sr-only"> (You · auto)</span>
                ) : null}
              </span>
            </div>
            {runtime?.status === 'Succeeded' ? (
              <span
                aria-hidden="true"
                className="shrink-0 text-[11px] font-semibold leading-none text-status-success"
              >
                ✓
              </span>
            ) : null}
          </div>
          <p className="truncate pl-5.5 text-[10px] leading-4 text-muted-foreground">
            {sublineText}
          </p>
        </div>
      );
      break;
    }
    default:
      return gateRole satisfies never;
  }

  return (
    <div
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-gate-role={gateRole}
      data-testid={`node-card-${node.id}`}
      {...(trimmedAgentId.length > 0 ? { 'data-agent-id': trimmedAgentId } : {})}
      className={joinClassNames('relative text-card-foreground', wrapperClass)}
    >
      {renderGateHandles(node.id, 'in', inputs, handleTopClass)}
      {renderGateHandles(node.id, 'out', outputs, handleTopClass)}

      {gateContent}

      <div className="sr-only">
        <span data-testid="agent-node-output-kind">
          <span className="sr-only">Output: </span>
          {outputStyle.label}
        </span>
        {turnId.length > 0 ? (
          <span data-testid="agent-node-turn-badge">{`Step: ${turnId}`}</span>
        ) : null}
        {runtime !== undefined ? (
          <NodeStatusBadge
            status={runtime.status}
            testId={`node-status-${node.id}`}
          />
        ) : null}
      </div>
    </div>
  );
}

function HarnessNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime, footerSlot, rosterAgents } = props;
  const ports = harnessNodePlugin.getPorts(node);

  if (!('Agent' in node.kind) && !('Harness' in node.kind)) {
    return (
      <NodeCardShell
        nodeId={node.id}
        title={node.label}
        kindLabel="Agent"
        kindBadgeTone="info"
        accentClass={HARNESS_ACCENT_CLASS}
        icon={<Terminal className="h-3 w-3" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
        agentId={getFlowNodeAgentId(node)}
      >
        <p className="text-status-error">
          Mismatched node kind for Agent plugin.
        </p>
      </NodeCardShell>
    );
  }

  const agentKind = 'Agent' in node.kind ? node.kind.Agent : null;
  const harnessKind = 'Harness' in node.kind ? node.kind.Harness : null;
  const resolvedAgent = resolveCardAgent(node, rosterAgents);
  const outputGlobs =
    agentKind !== null
      ? agentKind.output_globs
      : harnessKind !== null
        ? harnessKind.output_globs
        : [];
  const cardTitle =
    resolvedAgent.status === 'resolved'
      ? resolvedAgent.name
      : resolvedAgent.status === 'unknown'
        ? resolvedAgent.name
        : node.label.trim().length > 0
          ? node.label
          : resolvedAgent.name;
  const badgeText: string | null =
    resolvedAgent.status === 'unassigned' ? resolvedAgent.name : null;
  const promptPreviewText: string | null =
    agentKind !== null &&
    (agentKind.overrides?.main_prompt?.trim() ?? '').length > 0
      ? (agentKind.overrides?.main_prompt ?? '')
      : null;

  const globCount = outputGlobs.length;
  const globLabel =
    globCount === 1 ? '1 output glob' : `${String(globCount)} output globs`;

  const turnId = node.ui_meta?.turn_id?.trim() ?? '';
  const roleLabel = resolvedAgent.role;
  const subtitle =
    badgeText !== null ? `${badgeText} · ${roleLabel}` : roleLabel;
  const outputKind: OutputKind = resolvedAgent.outputKind;
  const outputStyle = getOutputKindBadgeStyle(outputKind);
  const gateRole = node.ui_meta?.gate_role ?? null;

  if (gateRole !== null) {
    return (
      <GateVariantCard
        node={node}
        gateRole={gateRole}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
        resolvedAgent={resolvedAgent}
        turnId={turnId}
      />
    );
  }

  return (
    <NodeCardShell
      nodeId={node.id}
      title={cardTitle}
      kindLabel="Agent"
      kindBadgeTone="info"
      accentClass={outputStyle.className}
      icon={<Terminal className="h-3 w-3" aria-hidden="true" />}
      selected={selected}
      runtime={runtime}
      inputs={ports.inputs}
      outputs={ports.outputs}
      widthClass="w-[212px]"
      minHeightClass="min-h-[82px]"
      agentId={resolvedAgent.agentId}
      headerRight={
        <span
          title={`Produces ${outputStyle.label}`}
          className="font-mono text-[10px] font-medium leading-none text-muted-foreground"
        >
          {`→ ${outputStyle.label}`}
        </span>
      }
      footerSlot={footerSlot}
    >
      <div className="space-y-0.5">
        <div className="flex min-w-0 items-center justify-between gap-1.5 text-[10px] leading-3.5 text-muted-foreground">
          <span
            data-testid={`agent-node-subtitle-${node.id}`}
            title={subtitle}
            className={joinClassNames(
              'min-w-0 truncate',
              resolvedAgent.status === 'unknown' ? 'font-mono' : '',
            )}
          >
            {roleLabel}
          </span>
          {badgeText !== null ? (
            <span
              data-testid={`harness-profile-${node.id}`}
              className="shrink-0 font-mono text-[9.5px] text-muted-foreground/85"
            >
              {badgeText}
            </span>
          ) : null}
        </div>

        {runtime === undefined && promptPreviewText !== null ? (
          <p
            data-testid={`harness-prompt-preview-${node.id}`}
            title={promptPreviewText}
            className="line-clamp-1 text-[10px] leading-3.5 text-card-foreground/75"
          >
            {truncatePrompt(promptPreviewText, 72)}
          </p>
        ) : null}

        <div className="sr-only">
          <span data-testid="agent-node-output-kind">
            {`Output: ${outputStyle.label}`}
          </span>
          {turnId.length > 0 ? (
            <span data-testid="agent-node-turn-badge">{`Step: ${turnId}`}</span>
          ) : null}
          <span data-testid={`harness-globs-${node.id}`}>{globLabel}</span>
        </div>
      </div>
    </NodeCardShell>
  );
}

function HarnessNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange, rosterAgents } = props;
  const agentPayload = 'Agent' in node.kind ? node.kind.Agent : null;
  const harnessPayload = 'Harness' in node.kind ? node.kind.Harness : null;
  const activeOutputGlobs =
    agentPayload !== null
      ? agentPayload.output_globs
      : harnessPayload !== null
        ? harnessPayload.output_globs
        : null;

  const incomingGlobsKey =
    activeOutputGlobs !== null ? activeOutputGlobs.join('\0') : '';

  const [trackedNodeId, setTrackedNodeId] = useState<NodeId>(node.id);
  const [lastPropGlobsKey, setLastPropGlobsKey] =
    useState<string>(incomingGlobsKey);
  const [globsText, setGlobsText] = useState<string>(() =>
    activeOutputGlobs !== null ? activeOutputGlobs.join('\n') : '',
  );

  if (trackedNodeId !== node.id) {
    setTrackedNodeId(node.id);
    setLastPropGlobsKey(incomingGlobsKey);
    setGlobsText(
      activeOutputGlobs !== null ? activeOutputGlobs.join('\n') : '',
    );
  } else if (
    activeOutputGlobs !== null &&
    incomingGlobsKey !== lastPropGlobsKey
  ) {
    setLastPropGlobsKey(incomingGlobsKey);
    if (!stringArraysEqual(parseGlobList(globsText), activeOutputGlobs)) {
      setGlobsText(activeOutputGlobs.join('\n'));
    }
  }

  if (agentPayload === null && harnessPayload === null) {
    return (
      <p className="text-xs text-status-error">
        Mismatched node kind for Agent config editor.
      </p>
    );
  }

  const resolvedAgent = resolveCardAgent(node, rosterAgents);
  const agentSummary = (
    <div className="space-y-1">
      <p className="text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
        Agent
      </p>
      <p
        data-testid="agent-editor-agent-name"
        className="text-xs font-medium text-foreground"
      >
        {resolvedAgent.name}
        {resolvedAgent.status === 'unknown' && resolvedAgent.agentId !== null ? (
          <span className="ml-1.5 font-mono font-normal text-muted-foreground">
            {resolvedAgent.agentId}
          </span>
        ) : null}
      </p>
      {resolvedAgent.status === 'resolved' ? (
        <p className="text-[11px] text-muted-foreground">
          {resolvedAgent.role} ·{' '}
          <span className="font-mono">{resolvedAgent.outputKind}</span>
        </p>
      ) : null}
    </div>
  );

  if (harnessPayload !== null) {
    return (
      <div className="space-y-4">
        {agentSummary}
        <div className="space-y-1">
          <p className="text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
            Output Globs
          </p>
          <p className="font-mono text-xs text-muted-foreground">
            {harnessPayload.output_globs.length > 0
              ? harnessPayload.output_globs.join(', ')
              : '(none)'}
          </p>
        </div>
        <p className="text-[11px] text-muted-foreground">
          Bound run snapshot nodes are read-only.
        </p>
      </div>
    );
  }

  if (agentPayload === null) {
    return (
      <p className="text-xs text-status-error">
        Mismatched node kind for Agent config editor.
      </p>
    );
  }

  const currentTurnId: string = node.ui_meta?.turn_id ?? '';
  const currentGateRole: FlowGateRole | '' = node.ui_meta?.gate_role ?? '';

  function emitAgentUpdate(
    patch: Partial<{
      readonly label: string;
      readonly overrides: AgentOverride | null;
      readonly output_globs: string[];
      readonly ui_meta: FlowNodeUiMeta;
    }>,
  ): void {
    if (agentPayload === null) {
      return;
    }
    const nextKind: NodeKind = {
      Agent: {
        agent_id: agentPayload.agent_id ?? null,
        overrides:
          patch.overrides !== undefined
            ? patch.overrides
            : (agentPayload.overrides ?? null),
        output_globs: patch.output_globs ?? agentPayload.output_globs,
      },
    };
    const nextUiMeta = patch.ui_meta ?? node.ui_meta;
    onChange({
      ...node,
      label: patch.label ?? node.label,
      kind: nextKind,
      ...(nextUiMeta !== undefined && nextUiMeta !== null
        ? { ui_meta: nextUiMeta }
        : {}),
    });
  }

  function updateUiMeta(patch: Partial<FlowNodeUiMeta>): void {
    const nextUiMeta: FlowNodeUiMeta = {
      ...(node.ui_meta ?? {}),
      ...patch,
    };
    emitAgentUpdate({ ui_meta: nextUiMeta });
  }

  return (
    <div className="space-y-4">
      <div className="space-y-1">
        {agentSummary}
        <p className="text-[11px] text-muted-foreground">
          Change the agent from the Replace tab.
        </p>
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-label-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Node Label
        </label>
        <input
          id={`harness-label-${node.id}`}
          type="text"
          value={node.label}
          onChange={(event) => {
            onChange({
              ...node,
              label: event.target.value,
            });
          }}
          className={EDITOR_INPUT_CLASS}
        />
      </div>

      {/* Turn Assignment */}
      <div className="space-y-1">
        <label
          htmlFor={`agent-node-turn-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Turn ID
        </label>
        <input
          id={`agent-node-turn-${node.id}`}
          data-testid="agent-node-turn-input"
          type="text"
          value={currentTurnId}
          onChange={(event) => {
            const nextVal = event.target.value;
            updateUiMeta({
              turn_id: nextVal.trim().length > 0 ? nextVal : null,
            });
          }}
          placeholder="e.g. turn-1"
          className={joinClassNames(EDITOR_INPUT_CLASS, 'font-mono')}
        />
      </div>

      {/* Gate Role Selector */}
      <div className="space-y-1">
        <label
          htmlFor={`agent-node-gate-role-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Gate Role
        </label>
        <select
          id={`agent-node-gate-role-${node.id}`}
          data-testid="agent-node-gate-role-select"
          value={currentGateRole}
          onChange={(event) => {
            const parsed = parseGateRole(event.target.value);
            updateUiMeta({ gate_role: parsed });
          }}
          className={EDITOR_INPUT_CLASS}
        >
          <option value="">None (Standard Agent)</option>
          <option value="AutoDecision">AutoDecision</option>
          <option value="LoopRouter">LoopRouter</option>
          <option value="HumanReview">HumanReview</option>
        </select>
      </div>

      {/* Can Talk To (Consult Peers) */}
      <div className="space-y-1">
        <label
          htmlFor={`agent-node-consults-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Can Talk To (Consult Agents)
        </label>
        <input
          id={`agent-node-consults-${node.id}`}
          data-testid="agent-node-consults-input"
          type="text"
          value={(node.ui_meta?.consult_agent_names ?? []).join(', ')}
          onChange={(event) => {
            const parsed = event.target.value
              .split(',')
              .map((entry) => entry.trim())
              .filter((entry) => entry.length > 0);
            updateUiMeta({
              consult_agent_names: parsed.length > 0 ? parsed : null,
            });
          }}
          placeholder="Comma-separated agent names"
          className={EDITOR_INPUT_CLASS}
        />
        <p className="text-[11px] text-muted-foreground">
          Peers this agent may consult ad-hoc without transferring turn ownership.
        </p>
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`agent-step-task-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Task for this step
        </label>
        <textarea
          id={`agent-step-task-${node.id}`}
          data-testid="agent-step-task-textarea"
          rows={4}
          value={agentPayload.overrides?.main_prompt ?? ''}
          onChange={(event) => {
            emitAgentUpdate({
              overrides: applyStepTaskOverride(
                agentPayload.overrides,
                event.target.value,
              ),
            });
          }}
          placeholder="Override what this agent does in this step..."
          className={EDITOR_MONO_TEXTAREA_CLASS}
        />
        <p className="text-[11px] text-muted-foreground">
          {
            "Leave empty to use the agent's own prompt. The step's input is added after your text unless you place {{prompt}} yourself."
          }
        </p>
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-globs-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Output Globs (comma or newline separated)
        </label>
        <textarea
          id={`harness-globs-${node.id}`}
          rows={2}
          value={globsText}
          onChange={(event) => {
            const nextText = event.target.value;
            setGlobsText(nextText);
            emitAgentUpdate({ output_globs: parseGlobList(nextText) });
          }}
          placeholder="dist/*.png, artifacts/*.glb"
          className={EDITOR_MONO_TEXTAREA_CLASS}
        />
      </div>
    </div>
  );
}

export const harnessNodePlugin: NodePlugin = {
  kind: 'Agent',
  displayName: 'Agent',
  description:
    'Runs a configured agent or local CLI harness over an isolated git worktree.',
  accentClass: HARNESS_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = {
      Agent: {
        agent_id: null,
        overrides: null,
        output_globs: [],
      },
    };
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label: 'Agent',
      position,
      kind,
      inputs: ports.inputs,
      outputs: ports.outputs,
    };
  },
  getPorts(node: FlowNode): {
    readonly inputs: readonly PortSchema[];
    readonly outputs: readonly PortSchema[];
  } {
    if (node.inputs.length === 0 && node.outputs.length === 0) {
      return createDefaultPortsForKind(node.kind);
    }
    return {
      inputs: node.inputs,
      outputs: node.outputs,
    };
  },
  CardComponent: HarnessNodeCard,
  ConfigEditorComponent: HarnessNodeConfigEditor,
};
