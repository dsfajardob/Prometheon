import { createContext, useContext, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import {
  agentKindOf,
  createDefaultPortsForKind,
  describeNodeAgent,
  getFlowNodeAgentId,
} from '@prometheon/contracts';
import type {
  AgentOverride,
  AgentProfile,
  FieldProvenance,
  FlowGateRole,
  FlowNode,
  FlowNodeUiMeta,
  FlowTurnDef,
  HarnessOverview,
  NodeAgentDescription,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  NodeRuntimeState,
  PortSchema,
} from '@prometheon/contracts';
import {
  Badge,
  FIELD_CLASS,
  Field,
  FieldDescription,
  FieldLabel,
  Icon,
  NodeStatusBadge,
  getLocale,
  part,
  translate,
  useI18n,
  joinClassNames,
} from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import { AssetWayBadges } from './AgentCard';
import { AgentNodeBack } from './AgentNodeBack';
import { PlanMeterRing } from './PlanMeterRing';
import { flowNodeHarnessId } from '@prometheon/contracts';
import { getDefaultProviderDisplayName, getOutputKindBadgeStyle } from './agentHelpers';
import { ModelControl } from './ModelControl';
import { MultiAgentControl, declaredOutputKind, useNodeHarnesses } from './MultiAgentControl';
import { NodeFallbackBadge } from './NodeFallbackBadge';
import {
  NodeCardShell,
  isNodeCardDisabled,
  resolveNodePartStatus,
  useZoomDetailTier,
} from './NodeCardShell';
import type { ZoomDetailTier } from './NodeCardShell';

const AGENT_ACCENT_CLASS: string =
  'border-status-running/35 bg-status-running/12 text-status-running';

const EDITOR_INPUT_CLASS: string = `${FIELD_CLASS} w-full`;

/** An agent card's least height (px, its `min-h-[82px]`), on both faces when it turns over. */
const AGENT_CARD_MIN_HEIGHT = 82;

const EDITOR_MONO_TEXTAREA_CLASS: string = `${FIELD_CLASS} h-auto w-full py-2 font-mono`;

const EDITOR_LABEL_CLASS: string = 'block text-xs font-medium text-muted-foreground';

const FlowStepsContext = createContext<readonly FlowTurnDef[]>([]);

export interface FlowStepsProviderProps {
  readonly steps: readonly FlowTurnDef[];
  readonly children: ReactNode;
}

export function FlowStepsProvider(props: FlowStepsProviderProps): ReactElement {
  return (
    <FlowStepsContext.Provider value={props.steps}>
      {props.children}
    </FlowStepsContext.Provider>
  );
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

function compactOverridePatch(next: AgentOverride): AgentOverride | null {
  return Object.values(next).some((entry) => entry !== undefined && entry !== null) ? next : null;
}

/**
 * The node's CLI, model and effort as one line (`Claude Code · opus · high`); null without a CLI.
 * An agent that runs its CLI's own default model says `defaultModel` in the model's place.
 */
function cliModelLine(
  node: FlowNode,
  rosterAgents: readonly AgentProfile[],
  harnesses: readonly HarnessOverview[],
  defaultModel: string,
): { readonly text: string; readonly override: string | null } | null {
  const harnessId = flowNodeHarnessId(node, rosterAgents);
  if (harnessId === null || harnessId.length === 0) return null;
  const agentId = getFlowNodeAgentId(node);
  const runtime = rosterAgents.find((agent) => agent.id === agentId)?.runtime;
  const own = runtime?.runtime_kind === 'cli_harness' ? runtime : null;
  const set = getFlowNodeModelOverride(node);
  const ownModel = own?.model?.trim() ?? '';
  const parts = [
    getDefaultProviderDisplayName(harnessId, harnesses),
    set.model ?? (ownModel.length > 0 ? ownModel : defaultModel),
    set.effort ?? own?.effort ?? null,
  ].filter((entry): entry is string => entry !== null && entry.trim().length > 0);
  return { text: parts.join(' · '), override: set.summary };
}

function getFlowNodeModelOverride(node: FlowNode): {
  readonly model: string | null;
  readonly effort: string | null;
  readonly summary: string | null;
} {
  const agentOverride = 'Agent' in node.kind ? (node.kind.Agent.overrides ?? null) : null;
  const uiOverride = node.ui_meta?.override_patch ?? null;
  const model = agentOverride?.model?.trim() || uiOverride?.model?.trim() || null;
  const effort = agentOverride?.effort?.trim() || uiOverride?.effort?.trim() || null;
  const parts = [model, effort].filter((entry): entry is string => entry !== null);
  return { model, effort, summary: parts.length > 0 ? parts.join(' · ') : null };
}

interface GateVariantCardProps {
  readonly node: FlowNode;
  readonly gateRole: FlowGateRole;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSchema[];
  readonly outputs: readonly PortSchema[];
  readonly described: NodeAgentDescription;
  readonly turnId: string;
  readonly disabled: boolean;
  readonly zoomTier: ZoomDetailTier;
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
              {...part('port', { variant: 'dot', kind: isInput ? 'input' : 'output' })}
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
    described,
    turnId,
    disabled,
    zoomTier,
  } = props;
  const { t } = useI18n();
  const outputStyle = getOutputKindBadgeStyle(described.outputKind);
  const trimmedAgentId = described.agentId ?? '';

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
              {...part('well')}
              aria-hidden="true"
              data-selected={selected ? 'true' : 'false'}
              className={joinClassNames(
                'prometheon-node-card flex h-[34px] w-[34px] rotate-45 items-center justify-center rounded-md border transition-[border-color,box-shadow,background-color]',
                disabled ? 'opacity-60 bg-muted/60 border-dashed' : 'bg-card',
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
                  '-rotate-45 text-2xs leading-none',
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
            className="max-w-full truncate text-2xs font-medium leading-tight text-muted-foreground"
          >
            {displayLabel}
          </span>
          {disabled ? (
            <Badge
              tone="neutral"
              testId={`node-card-disabled-badge-${node.id}`}
              className="px-1.5 py-0 text-2xs"
            >
              {t('nodes.disabled')}
            </Badge>
          ) : null}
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
        'prometheon-node-card w-[124px] rounded-lg border px-2.5 py-1.5 text-card-foreground transition-[border-color,box-shadow,background-color]',
        disabled ? 'opacity-60 bg-muted/60 border-dashed' : 'bg-card',
        selected ? 'border-primary' : 'border-border hover:border-border-strong',
      );
      handleTopClass = 'top-1/2';
      gateContent = (
        <div className="flex min-w-0 flex-col items-center gap-1">
          <div className="flex min-w-0 items-center justify-center gap-1.5">
            <Icon name="arrow-left-right"
              className="h-3 w-3 shrink-0 text-muted-foreground"
              aria-hidden="true"
            />
            <Icon name="play"
              className="h-2.5 w-2.5 shrink-0 text-card-foreground"
              aria-hidden="true"
            />
            <span
              data-testid="agent-node-gate-badge"
              className="truncate text-2xs font-semibold leading-4 text-card-foreground"
            >
              <span className="sr-only">⇄ ▷ </span>
              {displayLabel}
            </span>
          </div>
          {disabled ? (
            <Badge
              tone="neutral"
              testId={`node-card-disabled-badge-${node.id}`}
              className="px-1.5 py-0 text-2xs"
            >
              {t('nodes.disabled')}
            </Badge>
          ) : null}
        </div>
      );
      break;
    }
    case 'HumanReview': {
      const displayLabel =
        node.label.trim().length > 0 ? node.label : t('nodes.gate.youAuto');
      const sublineText =
        described.state === 'unknown'
          ? described.subtitle
          : described.state === 'resolved' &&
              described.role !== null &&
              described.role.length > 0
            ? described.role
            : displayLabel === t('nodes.gate.youAuto')
              ? t('nodes.gate.humanReview')
              : t('nodes.gate.youAuto');
      wrapperClass = joinClassNames(
        'prometheon-node-card w-[184px] rounded-lg border px-3 py-2 text-card-foreground transition-[border-color,box-shadow,background-color]',
        disabled ? 'opacity-60 bg-muted/60 border-dashed' : 'bg-card',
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
                className="flex h-4 w-4 shrink-0 items-center justify-center rounded-sm bg-status-warning/12 text-status-warning"
              >
                <Icon name="user" className="h-3 w-3" aria-hidden="true" />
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
            <div className="flex shrink-0 items-center gap-1">
              {disabled ? (
                <Badge
                  tone="neutral"
                  testId={`node-card-disabled-badge-${node.id}`}
                  className="px-1.5 py-0 text-2xs"
                >
                  {t('nodes.disabled')}
                </Badge>
              ) : null}
              {runtime?.status === 'Succeeded' ? (
                <span
                  aria-hidden="true"
                  className="shrink-0 text-2xs font-semibold leading-none text-status-success"
                >
                  ✓
                </span>
              ) : null}
            </div>
          </div>
          {zoomTier !== 'far' ? (
            <p className="truncate pl-5.5 text-2xs leading-4 text-muted-foreground">
              {sublineText}
            </p>
          ) : null}
        </div>
      );
      break;
    }
    default:
      return gateRole satisfies never;
  }

  return (
    <div
      {...part('node-card', {
        variant: 'standard',
        kind: 'gate',
        state: { selected, disabled },
        status: resolveNodePartStatus(runtime?.status),
      })}
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-disabled={disabled ? 'true' : 'false'}
      data-zoom-tier={zoomTier}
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
          <span className="sr-only">{t('nodes.outputPrefix')}</span>
          {outputStyle.label}
        </span>
        {turnId.length > 0 ? (
          <span data-testid="agent-node-turn-badge">{t('nodes.stepPrefix', { step: turnId })}</span>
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

/** The live pre-trip counter of the loop or stall guard on a running node, in plain words. */
function GuardWarningBadge(props: { readonly runtime: NodeRuntimeState | undefined; readonly nodeId: string }): ReactElement | null {
  const { t } = useI18n();
  const warning = props.runtime?.status === 'Running' ? props.runtime.guardWarning : null;
  if (warning === null || warning === undefined) return null;
  const { count, limit } = warning;
  const text = warning.reason === 'silence'
    ? t(count === 1 ? 'nodes.guard.quiet.one' : 'nodes.guard.quiet.other', { count })
    : warning.tool_name != null && warning.tool_name.length > 0
      ? t('nodes.guard.repeating', { tool: warning.tool_name })
      : t('nodes.guard.repeated', { count });
  const stopsAt = t(warning.reason === 'silence' ? 'nodes.guard.minutes' : 'nodes.guard.repeats', { count: limit });
  return (
    <div className="pt-0.5">
      <Badge tone="warning" testId={`agent-node-guard-badge-${props.nodeId}`} title={t('nodes.guard.stopsAt', { limit: stopsAt })} className="max-w-full truncate px-1.5 py-0 text-2xs tabular-nums">
        {text}
      </Badge>
    </div>
  );
}

function AgentNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime, footerSlot, rosterAgents } = props;
  const { t } = useI18n();
  const ports = agentNodePlugin.getPorts(node);
  const zoomTier = useZoomDetailTier();
  const isDisabled = isNodeCardDisabled(node);
  const harnesses = useNodeHarnesses();
  const flowSteps = useContext(FlowStepsContext);
  // Turned over or not, per card and never saved: the card stays mounted while the flow is edited.
  const [turned, setTurned] = useState(false);

  if (!('Agent' in node.kind) && !('Harness' in node.kind)) {
    return (
      <NodeCardShell
        node={node}
        nodeId={node.id}
        title={node.label}
        kindLabel={t('modelControl.layer.agent')}
        kindBadgeTone="info"
        accentClass={AGENT_ACCENT_CLASS}
        icon={<Icon name="terminal" className="h-3 w-3" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        disabled={isDisabled}
        zoomTier={zoomTier}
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

  const described = describeNodeAgent(node, rosterAgents);
  const rosterAgent = rosterAgents?.find((a) => a.id === described.agentId);
  const isAssetWorker =
    rosterAgent !== undefined && agentKindOf(rosterAgent.runtime) === 'asset_worker';
  const workerBlock =
    rosterAgent?.runtime.runtime_kind === 'cli_harness' ? rosterAgent.runtime.asset_worker : undefined;
  // An asset worker's path: the node's own replacement first, then the worker's.
  const assetOutputPath =
    workerBlock != null
      ? (('Agent' in node.kind ? node.kind.Agent.overrides?.asset_output_path : null) ?? workerBlock.output_path)
      : null;
  const outputGlobs =
    'Agent' in node.kind
      ? node.kind.Agent.output_globs
      : 'Harness' in node.kind
        ? node.kind.Harness.output_globs
        : [];
  const promptPreviewText: string | null =
    'Agent' in node.kind &&
    (node.kind.Agent.overrides?.main_prompt?.trim() ?? '').length > 0
      ? (node.kind.Agent.overrides?.main_prompt ?? '')
      : null;

  const globCount = outputGlobs.length;
  const globLabel =
    t(globCount === 1 ? 'nodes.agent.globs.one' : 'nodes.agent.globs.other', { count: globCount });

  const turnId = node.ui_meta?.turn_id?.trim() ?? '';
  // The output it declares (AGENTS.md §6.3), as the Multi-agent rule reads it: its step's kind for
  // it, else the node's, else its agent's; a checker step says Verdict even over an "Any" agent.
  const outputStyle = getOutputKindBadgeStyle(declaredOutputKind(node, rosterAgents ?? []) ?? described.outputKind);
  const gateRole = node.ui_meta?.gate_role ?? null;
  // Near zoom names the step, its output and the CLI in words (AGENTS.md §6.3); the step's own
  // title and output name when the flow's steps are known, else its id and the agent's kind.
  const step = turnId.length > 0 ? flowSteps.find((entry) => entry.id === turnId) : undefined;
  const stepLabel = step !== undefined && step.title.trim().length > 0 ? step.title.trim() : turnId;
  const outputName = step?.output_name?.trim() ?? '';
  const outSpec = outputName.length > 0 ? `${outputName} · ${outputStyle.label}` : outputStyle.label;
  // The words around the output in this language ("Out: " and ""), so its name alone can give way.
  const outWords = t('nodes.agent.out', { spec: '\u0000' }).split('\u0000');
  const outAround: readonly [string, string] = [outWords[0] ?? '', outWords.slice(1).join('')];
  const cliLine = cliModelLine(node, rosterAgents ?? [], harnesses, t('summary.defaultModel'));

  if (gateRole !== null) {
    return (
      <GateVariantCard
        node={node}
        gateRole={gateRole}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
        described={described}
        turnId={turnId}
        disabled={isDisabled}
        zoomTier={zoomTier}
      />
    );
  }

  const card = (
    <NodeCardShell
      node={node}
      nodeId={node.id}
      title={described.title}
      kindLabel={t('modelControl.layer.agent')}
      kindBadgeTone="info"
      accentClass={outputStyle.className}
      icon={<Icon name="terminal" className="h-3 w-3" aria-hidden="true" />}
      selected={selected}
      runtime={runtime}
      disabled={isDisabled}
      zoomTier={zoomTier}
      inputs={ports.inputs}
      outputs={ports.outputs}
      widthClass="w-[212px]"
      minHeightClass="min-h-[82px]"
      agentId={described.agentId}
      headerRight={
        <span className="inline-flex items-center gap-1.5">
          <PlanMeterRing harnessId={flowNodeHarnessId(node, rosterAgents ?? [])} testId={`agent-node-plan-ring-${node.id}`} />
          {zoomTier === 'near' ? null : (
            <span
              title={t('nodes.agent.produces', { kind: outputStyle.label })}
              className="font-mono text-2xs font-medium leading-none text-muted-foreground"
            >
              {`→ ${outputStyle.label}`}
            </span>
          )}
        </span>
      }
      middleSlot={
        <p
          data-testid={`agent-node-subtitle-${node.id}`}
          title={described.subtitle}
          className="truncate text-2xs leading-4 text-muted-foreground"
        >
          {described.subtitle}
        </p>
      }
      footerSlot={footerSlot}
      // It turns over (decision 8) except at far zoom, where a back cannot be read. One least
      // height on both faces, the front's own, so the node's box never changes on a turn.
      turn={zoomTier === 'far' ? undefined : {
        turned,
        onTurnedChange: setTurned,
        label: described.title,
        minHeight: AGENT_CARD_MIN_HEIGHT,
        renderBack: () => (
          <AgentNodeBack
            node={node}
            agent={rosterAgent}
            agentName={described.agentName}
            agentId={described.agentId}
            cliLine={cliLine?.text ?? null}
            outSpec={outSpec}
            outPlace={assetOutputPath ?? (outputGlobs.length > 0 ? outputGlobs.join(', ') : null)}
            harnesses={harnesses}
            runtime={runtime}
            agents={rosterAgents ?? []}
            // Turns back; the click goes on to the node, which selects it and opens its panel.
            onEdit={() => { setTurned(false); }}
          />
        ),
      }}
    >
      <div className="space-y-0.5">
        <div className="flex min-w-0 items-center justify-between gap-1.5 text-2xs leading-4 text-muted-foreground">
          <span
            data-testid={`agent-node-subtitle-${node.id}`}
            title={described.subtitle}
            className="min-w-0 truncate"
          >
            {described.subtitle}
          </span>
        </div>

        {cliLine !== null ? (
          <p
            data-testid={`agent-node-cli-${node.id}`}
            data-node-override={cliLine.override !== null ? 'true' : undefined}
            title={cliLine.override !== null ? t('nodes.agent.nodeOverrideTitle', { summary: cliLine.override }) : cliLine.text}
            className={joinClassNames('truncate font-mono text-2xs leading-4', cliLine.override !== null ? 'text-card-foreground' : 'text-muted-foreground')}
          >
            {cliLine.text}
          </p>
        ) : null}
        {/* Step and output share one line, so the card keeps the height its step frame is laid out for
            (an estimate, not a measure). The step reads in full; in a wider type the output's name gives
            way first, so its kind stays readable. Both are whole in their titles. */}
        <p data-testid={`agent-node-step-line-${node.id}`} className="flex min-w-0 items-baseline gap-1 text-2xs leading-4 text-muted-foreground">
          {turnId.length > 0 ? (
            <>
              <span data-testid="agent-node-turn-badge" title={t('nodes.stepPrefix', { step: stepLabel })} className="max-w-[60%] shrink-0 truncate">
                {t('nodes.stepPrefix', { step: stepLabel })}
              </span>
              <span aria-hidden="true">·</span>
            </>
          ) : null}
          <span data-testid="agent-node-output-kind" title={t('nodes.agent.produces', { kind: outSpec })} className="flex min-w-0 items-baseline overflow-hidden whitespace-pre">
            <span className="shrink-0">{outAround[0]}</span>
            {outputName.length > 0 ? (
              <>
                <span className="min-w-0 truncate">{outputName}</span>
                <span className="shrink-0">{' · '}</span>
              </>
            ) : null}
            <span className="shrink-0">{outputStyle.label}</span>
            {outAround[1].length > 0 ? <span className="shrink-0">{outAround[1]}</span> : null}
          </span>
        </p>

        {rosterAgent !== undefined ? (
          <AssetWayBadges
            runtime={rosterAgent.runtime}
            testId={`agent-node-asset-ways-${node.id}`}
            className="pt-0.5"
          />
        ) : null}

        {assetOutputPath !== null ? (
          <p
            data-testid={`agent-node-output-path-${node.id}`}
            title={t('nodes.agent.savesIn', { path: assetOutputPath })}
            className="flex min-w-0 items-center gap-1 text-2xs leading-4 text-muted-foreground"
          >
            <Icon name="folder-open" className="h-3 w-3 shrink-0" aria-hidden="true" />
            <span className="min-w-0 truncate font-mono">{assetOutputPath}</span>
          </p>
        ) : null}

        {runtime === undefined && promptPreviewText !== null ? (
          <p
            data-testid={`harness-prompt-preview-${node.id}`}
            title={promptPreviewText}
            className="line-clamp-1 text-2xs leading-4 text-card-foreground/75"
          >
            {truncatePrompt(promptPreviewText, 72)}
          </p>
        ) : null}

        <GuardWarningBadge runtime={runtime} nodeId={node.id} />
        <NodeFallbackBadge
          agent={rosterAgent}
          testId={`agent-node-fallback-badge-${node.id}`}
          invocationId={runtime?.invocationId ?? null}
          status={runtime?.status}
        />

        <span data-testid={`harness-globs-${node.id}`} className="sr-only">{globLabel}</span>
      </div>
    </NodeCardShell>
  );

  // The shell's border shows the run status, so an asset worker's own frame is a tinted mat around it.
  return isAssetWorker ? (
    <div
      data-testid={`agent-node-asset-frame-${node.id}`}
      data-agent-kind="asset_worker"
      className="rounded-2xl bg-status-warning/12 p-[3px]"
    >
      {card}
    </div>
  ) : (
    card
  );
}

function AgentNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange, rosterAgents, isReviewAdviser, onStopsYoloChange } = props;
  const { t } = useI18n();
  const flowSteps = useContext(FlowStepsContext);
  const activeOutputGlobs =
    'Agent' in node.kind
      ? node.kind.Agent.output_globs
      : 'Harness' in node.kind
        ? node.kind.Harness.output_globs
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

  if ('Harness' in node.kind) {
    const harnessPayload = node.kind.Harness;
    return (
      <div className="space-y-4">
        <div className="space-y-1">
          <p className={EDITOR_LABEL_CLASS}>{t('nodes.agent.outputGlobs')}</p>
          <p className="font-mono text-xs text-muted-foreground">
            {harnessPayload.output_globs.length > 0
              ? harnessPayload.output_globs.join(', ')
              : t('nodes.none')}
          </p>
        </div>
        <p className="text-2xs text-muted-foreground">
          {t('nodes.agent.readOnly')}
        </p>
      </div>
    );
  }

  if (!('Agent' in node.kind)) {
    return (
      <p className="text-xs text-status-error">
        Mismatched node kind for Agent config editor.
      </p>
    );
  }

  const agentPayload = node.kind.Agent;
  const matchedRosterAgent =
    agentPayload.agent_id != null
      ? rosterAgents?.find((entry) => entry.id === agentPayload.agent_id)
      : undefined;
  const cliBase =
    matchedRosterAgent?.runtime.runtime_kind === 'cli_harness'
      ? matchedRosterAgent.runtime
      : null;
  const flowModelOverride = getFlowNodeModelOverride(node);
  const flowModelProvenance: FieldProvenance = {
    layer: flowModelOverride.model !== null ? 'flow_node' : 'agent',
    supported: true,
  };
  const flowEffortProvenance: FieldProvenance = {
    layer: flowModelOverride.effort !== null ? 'flow_node' : 'agent',
    supported: true,
  };
  const currentTurnId: string = node.ui_meta?.turn_id ?? '';
  const hasCurrentTurnInSteps =
    currentTurnId.length === 0 ||
    flowSteps.some((step) => step.id === currentTurnId);
  const currentGateRole: FlowGateRole | '' = node.ui_meta?.gate_role ?? '';
  const stopsYolo = node.ui_meta?.stops_yolo ?? true;

  function emitAgentUpdate(
    patch: Partial<{
      readonly label: string;
      readonly overrides: AgentOverride | null;
      readonly output_globs: string[];
      readonly ui_meta: FlowNodeUiMeta;
    }>,
  ): void {
    const nextKind: NodeKind = {
      Agent: {
        agent_id: agentPayload.agent_id ?? null,
        overrides:
          patch.overrides !== undefined
            ? patch.overrides
            : (agentPayload.overrides ?? null),
        output_globs: patch.output_globs ?? agentPayload.output_globs,
        required_output: agentPayload.required_output ?? null,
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
        <label htmlFor={`harness-label-${node.id}`} className={EDITOR_LABEL_CLASS}>
          {t('nodes.nodeLabel')}
        </label>
        <input
          {...part('field', { size: 'md' })}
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

      {/* Step Assignment */}
      <div className="space-y-1">
        <label htmlFor={`agent-node-turn-${node.id}`} className={EDITOR_LABEL_CLASS}>
          {t('nodes.agent.step')}
        </label>
        <select
          {...part('field', { size: 'md' })}
          id={`agent-node-turn-${node.id}`}
          data-testid="agent-node-turn-input"
          value={currentTurnId}
          onChange={(event) => {
            const nextVal = event.target.value;
            updateUiMeta({
              turn_id: nextVal.trim().length > 0 ? nextVal : null,
            });
          }}
          className={EDITOR_INPUT_CLASS}
        >
          <option value="">{t('nodes.agent.noStep')}</option>
          {flowSteps.map((step) => (
            <option key={step.id} value={step.id}>
              {step.title}
            </option>
          ))}
          {!hasCurrentTurnInSteps ? (
            <option value={currentTurnId}>{currentTurnId}</option>
          ) : null}
        </select>
      </div>

      {isReviewAdviser === true ? (
        <Field>
          <div className="flex items-center justify-between gap-3">
            <FieldLabel htmlFor={`agent-node-stops-yolo-${node.id}`}>
              {t('nodes.agent.stopsYolo')}
            </FieldLabel>
            <input
              {...part('switch', { state: { checked: stopsYolo } })}
              id={`agent-node-stops-yolo-${node.id}`}
              data-testid="agent-node-stops-yolo-switch"
              type="checkbox"
              role="switch"
              aria-checked={stopsYolo}
              aria-describedby={`agent-node-stops-yolo-desc-${node.id}`}
              checked={stopsYolo}
              onChange={(event): void => {
                const next = event.currentTarget.checked;
                if (onStopsYoloChange !== undefined) {
                  onStopsYoloChange(next);
                } else {
                  updateUiMeta({ stops_yolo: next });
                }
              }}
              className="size-3.5 shrink-0 cursor-pointer accent-primary focus:ring-ring"
            />
          </div>
          <FieldDescription id={`agent-node-stops-yolo-desc-${node.id}`}>
            {t('nodes.agent.stopsYoloHint')}
          </FieldDescription>
        </Field>
      ) : null}

      {/* Gate Role Selector */}
      <div className="space-y-1">
        <label
          htmlFor={`agent-node-gate-role-${node.id}`}
          className={EDITOR_LABEL_CLASS}
        >
          {t('nodes.agent.gateRole')}
        </label>
        <select
          {...part('field', { size: 'md' })}
          id={`agent-node-gate-role-${node.id}`}
          data-testid="agent-node-gate-role-select"
          value={currentGateRole}
          onChange={(event) => {
            const parsed = parseGateRole(event.target.value);
            updateUiMeta({ gate_role: parsed });
          }}
          className={EDITOR_INPUT_CLASS}
        >
          <option value="">{t('nodes.agent.gate.none')}</option>
          <option value="AutoDecision">{t('nodes.agent.gate.AutoDecision')}</option>
          <option value="LoopRouter">{t('nodes.agent.gate.LoopRouter')}</option>
          <option value="HumanReview">{t('nodes.agent.gate.HumanReview')}</option>
        </select>
      </div>

      {/* Can Talk To (Consult Peers) */}
      <div className="space-y-1">
        <label
          htmlFor={`agent-node-consults-${node.id}`}
          className={EDITOR_LABEL_CLASS}
        >
          {t('nodes.agent.canTalk')}
        </label>
        <input
          {...part('field', { size: 'md' })}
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
          placeholder={t('nodes.agent.canTalkPlaceholder')}
          className={EDITOR_INPUT_CLASS}
        />
        <p className="text-2xs text-muted-foreground">
          {t('nodes.agent.canTalkHint')}
        </p>
      </div>

      <div className="space-y-1">
        <label htmlFor={`agent-step-task-${node.id}`} className={EDITOR_LABEL_CLASS}>
          {t('nodes.agent.task')}
        </label>
        <textarea
          {...part('field', { size: 'md' })}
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
          placeholder={t('nodes.agent.taskPlaceholder')}
          className={EDITOR_MONO_TEXTAREA_CLASS}
        />
        <p className="text-2xs text-muted-foreground">
          {
            "Leave empty to use the agent's own prompt. The step's input is added after your text unless you place {{prompt}} yourself."
          }
        </p>
      </div>

      {cliBase !== null || flowModelOverride.summary !== null ? (
        <div className="space-y-1">
          <p className={EDITOR_LABEL_CLASS}>{t('nodes.agent.modelEffort')}</p>
          <ModelControl
            boundLayer="flow_node"
            provider={agentPayload.overrides?.provider ?? cliBase?.provider ?? 'claude'}
            model={flowModelOverride.model ?? cliBase?.model ?? null}
            effort={flowModelOverride.effort ?? cliBase?.effort ?? null}
            modelProvenance={flowModelProvenance}
            effortProvenance={flowEffortProvenance}
            harnesses={[]}
            agentLabel={node.label}
            modelTestId={`agent-node-model-select-${node.id}`}
            effortTestId={`agent-node-effort-select-${node.id}`}
            resetTestId={`agent-node-model-reset-${node.id}`}
            onChange={(next): void => {
              emitAgentUpdate({
                overrides: compactOverridePatch({ ...(agentPayload.overrides ?? {}), model: next.model, effort: next.effort }),
              });
            }}
            onReset={(): void => {
              const uiPatch = node.ui_meta?.override_patch ?? null;
              emitAgentUpdate({
                overrides: compactOverridePatch({ ...(agentPayload.overrides ?? {}), model: null, effort: null }),
                ...(node.ui_meta !== undefined && node.ui_meta !== null && uiPatch !== null
                  ? { ui_meta: { ...node.ui_meta, override_patch: compactOverridePatch({ ...uiPatch, model: null, effort: null }) } }
                  : {}),
              });
            }}
          />
        </div>
      ) : null}

      {/* Workers and checkers: a gate decides or waits for the person and has no work to split. */}
      <MultiAgentControl
        node={node}
        harnessId={flowNodeHarnessId(node, rosterAgents ?? [])}
        checked={(agentPayload.overrides?.multi_agent ?? node.ui_meta?.override_patch?.multi_agent) === true}
        subAgentsOff={(agentPayload.overrides?.sub_agents ?? node.ui_meta?.override_patch?.sub_agents) === false}
        idBase={`agent-node-multi-agent-${node.id}`}
        testId={`agent-node-multi-agent-${node.id}`}
        onCheckedChange={(next): void => {
          // Off at the bottom: off clears this layer, unless an older patch on the node says on.
          const fromPatch = node.ui_meta?.override_patch?.multi_agent === true;
          emitAgentUpdate({
            overrides: compactOverridePatch({ ...(agentPayload.overrides ?? {}), multi_agent: next ? true : fromPatch ? false : null }),
          });
        }}
      />

      <div className="space-y-1">
        <label htmlFor={`harness-globs-${node.id}`} className={EDITOR_LABEL_CLASS}>
          {t('nodes.agent.outputGlobsInput')}
        </label>
        <textarea
          {...part('field', { size: 'md' })}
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

export const agentNodePlugin: NodePlugin = {
  kind: 'Agent',
  get displayName(): string { return translate(getLocale(), 'modelControl.layer.agent'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.agent'); },
  accentClass: AGENT_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = {
      Agent: {
        agent_id: null,
        overrides: null,
        output_globs: [],
        required_output: null,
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
  CardComponent: AgentNodeCard,
  ConfigEditorComponent: AgentNodeConfigEditor,
};
