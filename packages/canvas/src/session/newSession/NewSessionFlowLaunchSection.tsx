import type { ReactElement } from 'react';
import { flowNodeHarnessId, getPluginSwitchValue } from '@prometheon/contracts';
import type {
  AgentOverride,
  AgentProfile,
  CardsBy,
  CreateSessionRequest,
  FieldValidationError,
  FlowId,
  FlowNode,
  FlowTemplateListEntry,
  NodeId,
  OverrideLayer,
  PluginSwitchOption,
  Project,
  SessionPreflightResponse,
} from '@prometheon/contracts';
import { isFlowNodeDisabled, useAgentRosterStore } from '@prometheon/domain';
import type { GitIdentityBlocker, Spec002ApiClient } from '@prometheon/domain';
import { MultiAgentControl, formatOverrideLayerLabel } from '@prometheon/nodes';
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Button,
  FIELD_CLASS,
  Icon,
  part,
  useI18n,
} from '@prometheon/ui';
import { IdentityBlockerList } from '../../home/CommitIdentityChip';
import { AssetOutputPathOverride, withOutputPath } from '../../workspace/ProjectAgentsOverridesView';
import { RepeatLaunchSection } from '../RepeatLaunchSection';
import { StudioLaunchReadiness, isStartAvailabilityCheck } from '../StudioLaunchReadiness';
import { SubFlowLaunchPreview } from '../SubFlowLaunchPreview';
import { setNodeEnabled } from '../launchFormHelpers';
import type { LaunchInputField } from '../launchFormHelpers';
import { LABEL_CLASS, setSessionNodeSwitch } from './newSessionHelpers';

export interface NewSessionFlowLaunchSectionProps {
  readonly selectedFlowId: FlowId | null;
  readonly selectedFlow: FlowTemplateListEntry | undefined;
  readonly resolvedFlows: readonly FlowTemplateListEntry[];
  readonly agents: readonly AgentProfile[];
  readonly agentNodes: readonly FlowNode[];
  readonly activeSwitches: readonly PluginSwitchOption[];
  readonly chosenProject: Project | undefined;
  readonly checkedFolderIds: ReadonlySet<string>;
  readonly spec002Client?: Spec002ApiClient | undefined;
  readonly choices: CreateSessionRequest;
  readonly preflight: SessionPreflightResponse | null;
  readonly preflightRefusal: string | null;
  readonly inputFields: readonly LaunchInputField[];
  readonly hasSpecStep: boolean;
  readonly hasCardsStep: boolean;
  readonly carriedPauses: number;
  readonly missingIdentity: readonly GitIdentityBlocker[];
  readonly launchSummary: readonly string[];
  readonly showChange: boolean;
  readonly launchFields: readonly FieldValidationError[];
  readonly isNodeOff: (node: FlowNode) => boolean;
  readonly onUpdateChoices: (updater: (prev: CreateSessionRequest) => CreateSessionRequest) => void;
  readonly onGivenChange: (given: NonNullable<CreateSessionRequest['given_values']> | null, typed: boolean) => void;
  readonly onRecheckIdentity: () => void;
  readonly onToggleShowChange: () => void;
  readonly onClearLaunchFields: () => void;
}

/** Sets the node's Multi-agent switch on the session layer; `null` leaves it to the flow. */
function withSessionMultiAgent(c: CreateSessionRequest, nodeId: NodeId, value: boolean | null): CreateSessionRequest {
  const others = (c.node_overrides ?? []).filter((o) => o.node_id !== nodeId);
  const changes: AgentOverride = { ...c.node_overrides?.find((o) => o.node_id === nodeId)?.changes };
  if (value === null) delete changes.multi_agent;
  else changes.multi_agent = value;
  const kept = Object.values(changes).some((entry) => entry !== undefined && entry !== null);
  return { ...c, node_overrides: kept ? [...others, { node_id: nodeId, changes }] : others };
}

export function NewSessionFlowLaunchSection(props: NewSessionFlowLaunchSectionProps): ReactElement {
  const {
    selectedFlowId,
    selectedFlow,
    resolvedFlows,
    agents,
    agentNodes,
    activeSwitches,
    chosenProject,
    checkedFolderIds,
    spec002Client,
    choices,
    preflight,
    preflightRefusal,
    inputFields,
    hasSpecStep,
    hasCardsStep,
    carriedPauses,
    missingIdentity,
    launchSummary,
    showChange,
    launchFields,
    isNodeOff,
    onUpdateChoices,
    onGivenChange,
    onRecheckIdentity,
    onToggleShowChange,
    onClearLaunchFields,
  } = props;
  const { t: tr } = useI18n();
  const harnesses = useAgentRosterStore((s) => s.harnesses);

  return (
    <section className="space-y-3" data-testid="new-session-flow-launch">
      {inputFields.map((field) => (
        <label key={field.nodeId} className="block">
          <span className={LABEL_CLASS}>{field.name}</span>
          <textarea
            {...part('field')}
            rows={2}
            data-testid={`new-session-input-${field.nodeId}`}
            value={field.value}
            onChange={(e) => {
              const value = e.target.value;
              onUpdateChoices((c) => ({ ...c, named_inputs: { ...(c.named_inputs ?? {}), [field.nodeId]: value } }));
            }}
            className={`${FIELD_CLASS} mt-1 h-auto w-full py-2`}
          />
        </label>
      ))}
      {hasSpecStep || hasCardsStep ? (
        <div className="flex flex-wrap gap-4 text-xs text-foreground">
          {hasSpecStep ? (
            <label className="inline-flex cursor-pointer items-center gap-2">
              <input
                {...part('checkbox', { state: { checked: choices.input_is_spec === true } })}
                type="checkbox"
                data-testid="new-session-input-is-spec"
                checked={choices.input_is_spec === true}
                onChange={(e) => { const on = e.target.checked; onUpdateChoices((c) => ({ ...c, input_is_spec: on })); }}
                className="size-3.5 accent-primary"
              />
              {tr('newSession.briefIsSpec')}
            </label>
          ) : null}
          {hasCardsStep ? (
            <label className="inline-flex cursor-pointer items-center gap-2">
              <input
                {...part('checkbox', { state: { checked: choices.cards_by === 'user' } })}
                type="checkbox"
                data-testid="new-session-cards-by-user"
                checked={choices.cards_by === 'user'}
                onChange={(e) => { const by: CardsBy = e.target.checked ? 'user' : 'agents'; onUpdateChoices((c) => ({ ...c, cards_by: by })); }}
                className="size-3.5 accent-primary"
              />
              {tr('newSession.iWriteCards')}
            </label>
          ) : null}
        </div>
      ) : null}
      <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-foreground" title={tr('newSession.reusePausesHint')}>
        <input
          {...part('checkbox', { state: { checked: choices.carry_over_breakpoints !== false } })}
          type="checkbox"
          data-testid="new-session-reuse-breakpoints"
          checked={choices.carry_over_breakpoints !== false}
          onChange={(e) => { const on = e.target.checked; onUpdateChoices((c) => ({ ...c, carry_over_breakpoints: on })); }}
          className="size-3.5 accent-primary"
        />
        {tr('newSession.reusePauses')}
        {carriedPauses > 0 ? <span className="tabular-nums text-muted-foreground">{`· ${String(carriedPauses)}`}</span> : null}
      </label>
      {missingIdentity.length > 0 ? (
        <Alert variant="warning" testId="new-session-missing-git-identity">
          <AlertTitle>{tr('newSession.gitIdentity')}</AlertTitle>
          <AlertDescription>
            <IdentityBlockerList blockers={missingIdentity} testId="new-session-missing-git-identity-list" />
            <Button variant="ghost" size="xs" testId="new-session-identity-check" onClick={onRecheckIdentity}>{tr('newSession.checkAgain')}</Button>
          </AlertDescription>
        </Alert>
      ) : null}
      {preflightRefusal !== null ? (
        <Alert variant="destructive" testId="new-session-preflight-refused">
          <AlertTitle>{tr('newSession.cannotStart')}</AlertTitle>
          <AlertDescription>{preflightRefusal}</AlertDescription>
        </Alert>
      ) : null}
      {(preflight?.report.checks ?? []).filter((c) => c.status !== 'Pass' && !isStartAvailabilityCheck(c)).map((c) => (
        <Alert key={c.id} variant={c.status === 'Fail' ? 'destructive' : 'warning'} testId={`new-session-preflight-${c.id}`}>
          <AlertTitle>{c.summary}</AlertTitle>
          {c.remediation != null ? <AlertDescription>{c.remediation}</AlertDescription> : null}
        </Alert>
      ))}
      {selectedFlow !== undefined ? (
        <StudioLaunchReadiness
          flow={selectedFlow}
          flows={resolvedFlows}
          agents={agents}
          choices={choices}
          report={preflight?.report ?? null}
          onGivenChange={onGivenChange}
        />
      ) : null}
      {selectedFlow !== undefined ? <SubFlowLaunchPreview flow={selectedFlow} flows={resolvedFlows} /> : null}
      <div className="flex items-start justify-between gap-3">
        <p data-testid="new-session-launch-summary" className="text-xs text-muted-foreground">{launchSummary.join(' ')}</p>
        <Button variant="ghost" size="sm" testId="new-session-change-toggle" ariaPressed={showChange} onClick={onToggleShowChange}>
          {tr('newSession.change')}
          <Icon name="chevron-down" />
        </Button>
      </div>
      {showChange ? (
        <div data-testid="new-session-change-panel" className="space-y-2 border-t border-border pt-3">
          <RepeatLaunchSection
            key={selectedFlowId ?? ''}
            flow={selectedFlow}
            choices={choices}
            errors={launchFields}
            onChange={(update) => { onClearLaunchFields(); onUpdateChoices(update); }}
          />
          {agentNodes.map((node) => {
            const sessionOv = choices.node_overrides?.find((o) => o.node_id === node.id)?.changes;
            const flowOv = ('Agent' in node.kind ? node.kind.Agent.overrides : null) ?? node.ui_meta?.override_patch ?? null;
            const matchedAgent = 'Agent' in node.kind && node.kind.Agent.agent_id != null
              ? agents.find((a) => a.id === ('Agent' in node.kind ? node.kind.Agent.agent_id : null))
              : undefined;
            return (
              <div key={node.id} className="space-y-1.5">
                <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
                  <input
                    {...part('checkbox', { state: { checked: !isNodeOff(node) } })}
                    type="checkbox"
                    data-testid={`new-session-node-${node.id}`}
                    checked={!isNodeOff(node)}
                    onChange={(e) => { const on = e.target.checked; onUpdateChoices((c) => setNodeEnabled(c, node.id, on, isFlowNodeDisabled(node))); }}
                    className="size-3.5 accent-primary"
                  />
                  {node.label}
                </label>
                {activeSwitches.map(({ pluginId, switchDef }) => {
                  const sVal = getPluginSwitchValue(sessionOv?.plugins, pluginId, switchDef.id);
                  const fVal = getPluginSwitchValue(flowOv?.plugins, pluginId, switchDef.id);
                  const aVal = getPluginSwitchValue(matchedAgent?.ui_meta?.plugins, pluginId, switchDef.id);
                  const layer: OverrideLayer = sVal !== undefined ? 'session' : fVal !== undefined ? 'flow_node' : 'agent';
                  const val = sVal ?? fVal ?? aVal ?? (switchDef.default_on === true);
                  const slug = `${pluginId}-${switchDef.id}`;
                  return (
                    <div key={slug} className="flex items-center justify-between gap-2 pl-5 text-xs">
                      <label className="flex cursor-pointer items-center gap-2 text-foreground">
                        <input
                          {...part('checkbox', { state: { checked: val } })}
                          type="checkbox"
                          data-testid={`new-session-node-switch-${slug}-${node.id}`}
                          checked={val}
                          onChange={(e) => { const on = e.currentTarget.checked; onUpdateChoices((c) => setSessionNodeSwitch(c, node.id, pluginId, switchDef.id, on)); }}
                          className="size-3.5 accent-primary"
                        />
                        <span>{switchDef.label}</span>
                      </label>
                      <div className="flex items-center gap-1.5">
                        <Badge variant="outline" testId={`new-session-node-switch-${slug}-provenance-${node.id}`}>{formatOverrideLayerLabel(layer)}</Badge>
                        {layer === 'session' ? (
                          <Button type="button" variant="link" size="xs" testId={`new-session-node-switch-${slug}-reset-${node.id}`} onClick={(): void => { onUpdateChoices((c) => setSessionNodeSwitch(c, node.id, pluginId, switchDef.id, null)); }} className="h-auto px-0 py-0 text-2xs">
                            <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{tr('ui.setting.reset')}</span>
                          </Button>
                        ) : null}
                      </div>
                    </div>
                  );
                })}
                {/* Not for a node left out; the control draws nothing on a gate or a checker (workers only). */}
                {isNodeOff(node) ? null : (
                <MultiAgentControl
                  compact
                  className="pl-5"
                  node={node}
                  agents={agents}
                  harnessId={sessionOv?.provider ?? flowNodeHarnessId(node, agents)}
                  harnesses={harnesses}
                  checked={(sessionOv?.multi_agent ?? flowOv?.multi_agent) === true}
                  subAgentsOff={(sessionOv?.sub_agents ?? flowOv?.sub_agents) === false}
                  idBase={`new-session-node-multi-agent-${node.id}`}
                  testId={`new-session-node-multi-agent-${node.id}`}
                  onCheckedChange={(next): void => {
                    // Same as the flow's value: the session layer leaves it to the flow.
                    const fromFlow = flowOv?.multi_agent === true;
                    onUpdateChoices((c) => withSessionMultiAgent(c, node.id, next === fromFlow ? null : next));
                  }}
                />
                )}
                <AssetOutputPathOverride
                  id={`new-session-node-output-path-${node.id}`}
                  className="pl-5"
                  boundLayer="session"
                  agent={matchedAgent}
                  flowNode={flowOv}
                  projectId={chosenProject?.id}
                  session={sessionOv}
                  folderClient={spec002Client}
                  folders={chosenProject?.linked_folders.filter((f) => checkedFolderIds.has(f.id))}
                  onChange={(next): void => {
                    onUpdateChoices((c) => {
                      const others = (c.node_overrides ?? []).filter((o) => o.node_id !== node.id);
                      const changes = withOutputPath(c.node_overrides?.find((o) => o.node_id === node.id)?.changes, next);
                      return { ...c, node_overrides: changes !== null ? [...others, { node_id: node.id, changes }] : others };
                    });
                  }}
                />
              </div>
            );
          })}
        </div>
      ) : null}
    </section>
  );
}
