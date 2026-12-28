import type { ReactElement } from 'react';
import type { FlowNode, FlowTurnDef, NodeId, TalkDirection, TalkLineStepOverride } from '@prometheon/contracts';
import { findTalkLineBetween, useFlowGraphStore } from '@prometheon/domain';
import type { TalkLinePatch } from '@prometheon/domain';
import { Icon, Input, Textarea, ToggleGroup, ToggleGroupItem, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

const DIRECTION_OPTIONS: readonly { readonly value: TalkDirection; readonly label: MessageKey; readonly title: MessageKey }[] = [
  { value: 'two_way', label: 'talkLine.both', title: 'talkLine.bothTitle' },
  { value: 'one_way', label: 'flowGraph.toolbar.forward', title: 'talkLine.forwardTitle' },
  { value: 'reverse', label: 'talkLine.reverse', title: 'talkLine.reverseTitle' },
];

const SMALL_FIELD = 'h-6 rounded-sm border border-input bg-field px-1.5 text-2xs text-foreground focus:border-ring focus:outline-none';

function parseLimit(raw: string): number | null {
  const parsed = Number(raw);
  return raw.trim().length > 0 && Number.isFinite(parsed) && parsed >= 1 ? Math.floor(parsed) : null;
}

function isStepMember(node: FlowNode | undefined, stepId: string): boolean {
  return node !== undefined && (node.ui_meta?.turn_id === stepId || (node.ui_meta?.turn_tasks ?? []).some((task) => task.turn_id === stepId));
}

/** Returns the overrides with one step's entry changed (created when missing). */
export function withStepOverride(
  overrides: readonly TalkLineStepOverride[] | null | undefined,
  turnId: string,
  patch: Partial<Omit<TalkLineStepOverride, 'turn_id'>>,
): TalkLineStepOverride[] {
  const list = overrides ?? [];
  return list.some((o) => o.turn_id === turnId)
    ? list.map((o) => (o.turn_id === turnId ? { ...o, ...patch } : o))
    : [...list, { turn_id: turnId, ...patch }];
}

export interface TalkLineSettingsPopoverProps {
  readonly fromNodeId: NodeId;
  readonly toNodeId: NodeId;
  readonly onBack: () => void;
}

/** Settings of the talk line between two agents, shown inside the on-card "Can talk" popover. */
export function TalkLineSettingsPopover(props: TalkLineSettingsPopoverProps): ReactElement {
  const { fromNodeId, toNodeId, onBack } = props;
  const { t } = useI18n();
  const flowUiMeta = useFlowGraphStore((s) => s.flowUiMeta);
  const nodes = useFlowGraphStore((s) => s.nodes);
  const fromNode = nodes.find((n) => n.id === fromNodeId);
  const toNode = nodes.find((n) => n.id === toNodeId);
  const line = findTalkLineBetween(flowUiMeta?.talk_lines, fromNodeId, toNodeId);
  const reversed = line !== undefined && line.from_node !== fromNodeId;
  const steps: readonly FlowTurnDef[] = (flowUiMeta?.turns ?? []).filter(
    (step) => isStepMember(fromNode, step.id) || isStepMember(toNode, step.id),
  );
  const update = (patch: TalkLinePatch): void => {
    useFlowGraphStore.getState().updateTalkLine(fromNodeId, toNodeId, patch);
  };
  const direction: TalkDirection = line?.direction ?? 'one_way';
  // Show the direction as seen from this card, so Forward always means "this agent asks".
  const shownDirection: TalkDirection = reversed && direction !== 'two_way' ? (direction === 'one_way' ? 'reverse' : 'one_way') : direction;
  const testPrefix = `talk-line-settings-${fromNodeId}-${toNodeId}`;

  return (
    <div data-testid={testPrefix} className="space-y-2.5 text-2xs">
      <div className="flex items-center gap-1 border-b border-border pb-1.5">
        <button
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          type="button"
          aria-label={t('talkLine.back')}
          data-testid={`${testPrefix}-back`}
          onClick={(event): void => {
            event.stopPropagation();
            onBack();
          }}
          className="cursor-pointer rounded-sm p-0.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
        >
          <Icon name="chevron-left" className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
        <span className="min-w-0 truncate font-semibold text-popover-foreground">
          {`${fromNode?.label ?? fromNodeId} · ${toNode?.label ?? toNodeId}`}
        </span>
      </div>

      <label className="flex cursor-pointer items-center gap-2 px-1 text-popover-foreground">
        <input
          {...part('checkbox', { state: { checked: line?.enabled ?? true } })}
          type="checkbox"
          checked={line?.enabled ?? true}
          data-testid={`${testPrefix}-enabled`}
          onChange={(event): void => {
            update({ enabled: event.currentTarget.checked ? null : false });
          }}
          className="size-3.5 accent-primary"
        />
        <span>{t('talkLine.on')}</span>
      </label>

      <div className="flex items-center justify-between gap-2 px-1">
        <span className="text-muted-foreground">{t('talkLine.whoAsks')}</span>
        <ToggleGroup
          size="xs"
          value={shownDirection}
          ariaLabel={t('talkLine.direction')}
          testId={`${testPrefix}-direction`}
          onValueChange={(next): void => {
            const picked = DIRECTION_OPTIONS.find((o) => o.value === next)?.value;
            if (picked === undefined) return;
            const stored: TalkDirection = reversed && picked !== 'two_way' ? (picked === 'one_way' ? 'reverse' : 'one_way') : picked;
            update({ direction: stored });
          }}
        >
          {DIRECTION_OPTIONS.map((o) => (
            <ToggleGroupItem key={o.value} value={o.value} title={t(o.title)} testId={`${testPrefix}-direction-${o.value}`}>
              {t(o.label)}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
      </div>

      <div className="flex items-center justify-between gap-2 px-1">
        <span className="text-muted-foreground">{t('talkLine.maxMessages')}</span>
        <Input
          type="number"
          min={1}
          value={line?.max_messages != null ? String(line.max_messages) : ''}
          placeholder={t('stepInspector.default')}
          ariaLabel={t('talkLine.maxMessages')}
          testId={`${testPrefix}-max`}
          onChange={(event): void => {
            update({ max_messages: parseLimit(event.currentTarget.value) });
          }}
          className="h-6 w-20 text-right tabular-nums"
        />
      </div>

      <Textarea
        rows={2}
        value={line?.purpose ?? ''}
        placeholder={t('talkLine.purposePlaceholder')}
        ariaLabel={t('talkLine.purpose')}
        testId={`${testPrefix}-purpose`}
        onChange={(event): void => {
          update({ purpose: event.currentTarget.value });
        }}
        className="resize-none text-2xs"
      />

      {steps.length > 0 ? (
        <div className="space-y-1">
          <div className="px-1 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">{t('talkLine.inSteps')}</div>
          {steps.map((step) => {
            const override = line?.step_overrides?.find((o) => o.turn_id === step.id);
            const enabledValue = override?.enabled == null ? '' : override.enabled ? 'on' : 'off';
            const setOverride = (patch: Partial<Omit<TalkLineStepOverride, 'turn_id'>>): void => {
              update({ step_overrides: withStepOverride(line?.step_overrides, step.id, patch) });
            };
            return (
              <div key={step.id} className="flex items-center gap-1 px-1">
                <span className="min-w-0 flex-1 truncate text-popover-foreground">{step.title}</span>
                <select
                  {...part('field', { size: 'xs' })}
                  aria-label={t('talkLine.inStep', { step: step.title })}
                  data-testid={`${testPrefix}-step-${step.id}-enabled`}
                  value={enabledValue}
                  onChange={(event): void => {
                    const v = event.currentTarget.value;
                    setOverride({ enabled: v === '' ? null : v === 'on' });
                  }}
                  className={SMALL_FIELD}
                >
                  <option value="">{t('stepInspector.default')}</option>
                  <option value="on">{t('talkLine.optOn')}</option>
                  <option value="off">{t('talkLine.optOff')}</option>
                </select>
                <input
                  {...part('field', { size: 'xs' })}
                  type="number"
                  min={1}
                  aria-label={t('talkLine.maxIn', { step: step.title })}
                  data-testid={`${testPrefix}-step-${step.id}-max`}
                  value={override?.max_messages != null ? String(override.max_messages) : ''}
                  placeholder={t('talkLine.max')}
                  onChange={(event): void => {
                    setOverride({ max_messages: parseLimit(event.currentTarget.value) });
                  }}
                  className={`${SMALL_FIELD} w-12 text-right tabular-nums`}
                />
              </div>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
