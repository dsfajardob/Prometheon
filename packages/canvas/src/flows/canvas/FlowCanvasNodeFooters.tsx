import { useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentId, NodeId } from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import {
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  TermHint,
  cn,
  part,
  useI18n,
} from '@prometheon/ui';
import { TalkLineSettingsPopover } from '../TalkLineSettingsPopover';
import type {
  CardPopoverKind,
  NodeConsultCandidateOption,
  NodeConsultPartnerEntry,
  NodeWirelessDataCandidate,
  NodeWirelessDataEntry,
} from '../flowCanvasTypes';
import { num } from './flowCanvasConstants';

export interface AgentDataInputsFooterProps {
  readonly nodeId: NodeId;
  readonly nodeLabel: string;
  readonly inputs: readonly NodeWirelessDataEntry[];
  readonly candidates: readonly NodeWirelessDataCandidate[];
  readonly isOpen: boolean;
  readonly compact?: boolean | undefined;
  readonly onOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
}

export function AgentDataInputsFooter(
  props: AgentDataInputsFooterProps,
): ReactElement {
  const { t } = useI18n();
  const {
    nodeId,
    nodeLabel,
    inputs,
    candidates,
    isOpen,
    compact = false,
    onOpenChange,
    onFocusDataNode,
  } = props;

  const flowInputCandidates = candidates.filter((c) => c.group === 'inputs');
  const upstreamOutputCandidates = candidates.filter(
    (c) => c.group === 'outputs',
  );
  const showCountOnly = compact || inputs.length > 1;
  const singleInput = !showCountOnly && inputs.length === 1 ? inputs[0] : undefined;

  const renderCandidateRow = (
    option: NodeWirelessDataCandidate,
  ): ReactElement => (
    <button
      key={option.nodeId}
      type="button"
      role="checkbox"
      {...part('menu-item', { tone: 'neutral', state: { checked: option.connected } })}
      aria-checked={option.connected}
      data-testid={`node-data-in-option-${nodeId}-${option.nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
        useFlowGraphStore
          .getState()
          .toggleWirelessDataLink(option.nodeId, nodeId);
      }}
      className={cn(
        'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-2xs transition-colors',
        option.connected
          ? 'bg-status-running/12 text-popover-foreground hover:bg-status-running/18'
          : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
      )}
    >
      <span className="flex min-w-0 items-center gap-2">
        <span
          aria-hidden="true"
          {...part('checkbox', { state: { checked: option.connected } })}
          className={cn(
            'flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm border transition-colors',
            option.connected
              ? 'border-status-running bg-status-running text-primary-foreground'
              : 'border-border-strong bg-background',
          )}
        >
          {option.connected ? <Icon name="check" className="h-2.5 w-2.5" /> : null}
        </span>
        <span
          aria-hidden="true"
          style={{ backgroundColor: option.dotColor }}
          className="h-1.5 w-1.5 shrink-0 rounded-full"
        />
        <span className="min-w-0 truncate font-medium">{option.label}</span>
      </span>
      <span className="flex shrink-0 items-center gap-1">
        <span
          {...part('badge', { variant: 'secondary', tone: 'neutral' })}
          className="rounded-sm border border-border bg-secondary px-1 py-0 font-mono text-4xs text-secondary-foreground"
        >
          {option.dataKindLabel}
        </span>
        {option.turnBadge !== null ? (
          <span className="text-4xs text-muted-foreground">
            {option.turnBadge}
          </span>
        ) : null}
      </span>
    </button>
  );

  const inputNamesTooltip = inputs.map((entry) => entry.label).join(', ');

  return (
    <div
      data-testid={`node-data-in-bar-${nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
      }}
      onDoubleClick={(event): void => {
        event.stopPropagation();
      }}
      className="flex h-[16px] min-w-0 items-center gap-0.5"
    >
      {singleInput !== undefined ? (
        <div className="flex min-w-0 items-center gap-0.5 overflow-hidden">
          <Icon name="arrow-down-right"
            className="h-2.5 w-2.5 shrink-0 text-status-running/80"
            aria-hidden="true"
          />
          <button
            type="button"
            {...part('chip', { tone: 'neutral' })}
            data-testid={`node-data-in-source-${nodeId}-${singleInput.nodeId}`}
            title={
              singleInput.turnBadge !== null
                ? t('flowCanvas.dataInputTurn', { label: singleInput.label, kind: singleInput.dataKindLabel, turn: singleInput.turnBadge })
                : t('flowCanvas.dataInput', { label: singleInput.label, kind: singleInput.dataKindLabel })
            }
            onClick={(event): void => {
              event.stopPropagation();
              onFocusDataNode?.(
                singleInput.nodeId,
                `${t('flowCanvas.dataInput', { label: singleInput.label, kind: singleInput.dataKindLabel })} → ${nodeLabel}`,
              );
            }}
            className="inline-flex h-[15px] max-w-[144px] min-w-0 cursor-pointer items-center truncate rounded-sm px-0.5 font-mono text-3xs leading-none text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
          >
            <span className="min-w-0 truncate">
              {singleInput.isStepOutput === true
                ? `${singleInput.label} · ${singleInput.dataKindLabel}`
                : singleInput.isWorkspace
                  ? singleInput.label
                  : `${singleInput.label} · ${singleInput.dataKindLabel}`}
            </span>
          </button>
        </div>
      ) : null}

      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          onOpenChange?.(nodeId, 'data-in', nextOpen);
        }}
        className="shrink-0"
      >
        <PopoverTrigger
          testId={`node-data-in-trigger-${nodeId}`}
          ariaLabel={t('flowCanvas.configureInputs', { node: nodeLabel })}
          className={
            inputs.length === 0 || showCountOnly
              ? '!border-0 !bg-transparent !shadow-none h-[15px] gap-0.5 px-1 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground hover:!bg-accent hover:text-foreground'
              : '!border-0 !bg-transparent !shadow-none h-[15px] px-0.5 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground/80 hover:!bg-accent hover:text-foreground'
          }
        >
          {inputs.length === 0 ? (
            <>
              <Icon name="arrow-down-right"
                className="h-2.5 w-2.5 shrink-0 text-status-running/80"
                aria-hidden="true"
              />
              <span>{t('flowCanvas.inputsChip')}</span>
            </>
          ) : showCountOnly ? (
            <span title={t('flowCanvas.dataInputsList', { names: inputNamesTooltip })}>{`⇥ ${String(inputs.length)}`}</span>
          ) : (
            <Icon name="plus" className="h-2.5 w-2.5" aria-hidden="true" />
          )}
        </PopoverTrigger>
        <PopoverContent
          align={inputs.length === 0 ? 'start' : 'end'}
          testId={`node-data-in-popover-${nodeId}`}
          className="z-50 w-64 rounded-xl p-2"
        >
          <div className="border-b border-border px-1.5 pb-1.5">
            <div className="flex items-center gap-1 text-2xs font-semibold text-popover-foreground">
              <Icon name="arrow-down-right"
                className="h-3 w-3 shrink-0 text-status-running"
                aria-hidden="true"
              />
              <span className="truncate">{t('flowCanvas.dataInputs')}</span>
            </div>
            <div className="truncate text-3xs text-muted-foreground">
              {t('flowCanvas.inputsFeeding', { node: nodeLabel })}
            </div>
          </div>

          <div className="prometheon-sidebar-scroll mt-1.5 max-h-52 space-y-1.5 overflow-y-auto pr-0.5">
            {candidates.length === 0 ? (
              <div className="px-2 py-3 text-center text-2xs text-muted-foreground">
                {t('flowCanvas.noUpstream')}
              </div>
            ) : (
              <>
                {flowInputCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.flowInputs')}
                    </div>
                    {flowInputCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
                {upstreamOutputCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.upstreamOutputs')}
                    </div>
                    {upstreamOutputCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
              </>
            )}
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}

export interface InputDataFeedsFooterProps {
  readonly nodeId: NodeId;
  readonly nodeLabel: string;
  readonly isWorkspace: boolean;
  readonly feeds: readonly NodeWirelessDataEntry[];
  readonly candidates: readonly NodeWirelessDataCandidate[];
  readonly isOpen: boolean;
  readonly onOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
}

export function InputDataFeedsFooter(
  props: InputDataFeedsFooterProps,
): ReactElement {
  const { t } = useI18n();
  const {
    nodeId,
    nodeLabel,
    isWorkspace,
    feeds,
    candidates,
    isOpen,
    onOpenChange,
    onFocusDataNode,
  } = props;

  const firstConsumer = feeds[0];
  const extraCount = Math.max(0, feeds.length - 1);

  return (
    <div
      data-testid={`node-data-feeds-bar-${nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
      }}
      onDoubleClick={(event): void => {
        event.stopPropagation();
      }}
      className="flex h-[16px] items-center justify-between gap-1"
    >
      {feeds.length > 0 ? (
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
          <span className="inline-flex shrink-0 items-center gap-0.5 font-mono text-3xs leading-none tabular-nums text-muted-foreground">
            <Icon name="arrow-up-right"
              className={cn(
                'h-2.5 w-2.5 shrink-0',
                isWorkspace
                  ? 'text-status-warning/80'
                  : 'text-status-running/80',
              )}
              aria-hidden="true"
            />
            <span>{t('flowCanvas.feedsCount', { n: num(feeds.length) })}</span>
          </span>
          {firstConsumer !== undefined ? (
            <button
              type="button"
              {...part('chip', { tone: 'neutral' })}
              data-testid={`node-data-feed-target-${nodeId}-${firstConsumer.nodeId}`}
              title={`${t('flowCanvas.feedsNode', { node: firstConsumer.label })}${firstConsumer.turnBadge !== null ? ` (${firstConsumer.turnBadge})` : ''}`}
              onClick={(event): void => {
                event.stopPropagation();
                onFocusDataNode?.(
                  firstConsumer.nodeId,
                  `${nodeLabel} → ${firstConsumer.label} (${t(feeds.length === 1 ? 'flowCanvas.feedsNodes.one' : 'flowCanvas.feedsNodes.other', { n: num(feeds.length) })})`,
                );
              }}
              className="inline-flex h-[15px] max-w-[92px] min-w-0 cursor-pointer items-center truncate rounded-sm px-0.5 text-3xs leading-none text-foreground/80 transition-colors hover:bg-accent hover:text-foreground"
            >
              <span className="min-w-0 truncate">{firstConsumer.label}</span>
            </button>
          ) : null}
        </div>
      ) : null}

      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          onOpenChange?.(nodeId, 'data-feeds', nextOpen);
        }}
        className="shrink-0"
      >
        <PopoverTrigger
          testId={`node-data-feeds-trigger-${nodeId}`}
          ariaLabel={t('flowCanvas.configureFeeds', { node: nodeLabel })}
          className={
            feeds.length === 0
              ? '!border-0 !bg-transparent !shadow-none h-[15px] gap-0.5 px-1 font-mono text-3xs font-normal leading-none text-muted-foreground hover:!bg-accent hover:text-foreground'
              : '!border-0 !bg-transparent !shadow-none h-[15px] px-0.5 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground/80 hover:!bg-accent hover:text-foreground'
          }
        >
          {feeds.length === 0 ? (
            <>
              <Icon name="arrow-up-right"
                className="h-2.5 w-2.5 shrink-0"
                aria-hidden="true"
              />
              <span>{t('flowCanvas.feedsChip')}</span>
            </>
          ) : extraCount > 0 ? (
            <span>{`+${String(extraCount)}`}</span>
          ) : (
            <Icon name="plus" className="h-2.5 w-2.5" aria-hidden="true" />
          )}
        </PopoverTrigger>
        <PopoverContent
          align="start"
          testId={`node-data-feeds-popover-${nodeId}`}
          className="z-50 w-64 rounded-xl p-2"
        >
          <div className="border-b border-border px-1.5 pb-1.5">
            <div className="flex items-center gap-1 text-2xs font-semibold text-popover-foreground">
              <Icon name="arrow-up-right"
                className={cn(
                  'h-3 w-3 shrink-0',
                  isWorkspace ? 'text-status-warning' : 'text-status-running',
                )}
                aria-hidden="true"
              />
              <span className="truncate">{t('flowCanvas.nodeFeeds', { node: nodeLabel })}</span>
            </div>
            <div className="truncate text-3xs text-muted-foreground">
              {t('flowCanvas.toggleFeeds')}
            </div>
          </div>

          <div className="prometheon-sidebar-scroll mt-1.5 max-h-52 space-y-0.5 overflow-y-auto pr-0.5">
            {candidates.length === 0 ? (
              <div className="px-2 py-3 text-center text-2xs text-muted-foreground">
                {t('flowCanvas.noTargets')}
              </div>
            ) : (
              candidates.map((option) => (
                <button
                  key={option.nodeId}
                  type="button"
                  role="checkbox"
                  {...part('menu-item', { tone: 'neutral', state: { checked: option.connected } })}
                  aria-checked={option.connected}
                  data-testid={`node-data-feeds-option-${nodeId}-${option.nodeId}`}
                  onClick={(event): void => {
                    event.stopPropagation();
                    useFlowGraphStore
                      .getState()
                      .toggleWirelessDataLink(nodeId, option.nodeId);
                  }}
                  className={cn(
                    'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-2xs transition-colors',
                    option.connected
                      ? 'bg-status-running/12 text-popover-foreground hover:bg-status-running/18'
                      : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
                  )}
                >
                  <span className="flex min-w-0 items-center gap-2">
                    <span
                      aria-hidden="true"
                      {...part('checkbox', { state: { checked: option.connected } })}
                      className={cn(
                        'flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm border transition-colors',
                        option.connected
                          ? 'border-status-running bg-status-running text-primary-foreground'
                          : 'border-border-strong bg-background',
                      )}
                    >
                      {option.connected ? (
                        <Icon name="check" className="h-2.5 w-2.5" />
                      ) : null}
                    </span>
                    <span
                      aria-hidden="true"
                      style={{ backgroundColor: option.dotColor }}
                      className="h-1.5 w-1.5 shrink-0 rounded-full"
                    />
                    <span className="min-w-0 truncate font-medium">
                      {option.label}
                    </span>
                  </span>
                  {option.turnBadge !== null ? (
                    <span
                      {...part('badge', { variant: 'secondary', tone: 'neutral' })}
                      className="shrink-0 rounded-sm border border-border bg-secondary px-1.5 py-0 text-4xs text-muted-foreground"
                    >
                      {option.turnBadge}
                    </span>
                  ) : null}
                </button>
              ))
            )}
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}

export interface AgentCanTalkFooterProps {
  readonly nodeId: NodeId;
  readonly nodeLabel: string;
  readonly partners: readonly NodeConsultPartnerEntry[];
  readonly candidates: readonly NodeConsultCandidateOption[];
  readonly isOpen: boolean;
  readonly compact?: boolean | undefined;
  readonly onOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusPartner?:
    | ((
        sourceNodeId: NodeId,
        agentId: AgentId | null,
        agentName: string,
        targetNodeIds: readonly NodeId[],
        turnAppearanceCount: number,
      ) => void)
    | undefined;
}

export function AgentCanTalkFooter(props: AgentCanTalkFooterProps): ReactElement {
  const { t } = useI18n();
  const {
    nodeId,
    nodeLabel,
    partners,
    candidates,
    isOpen,
    compact = false,
    onOpenChange,
    onFocusPartner,
  } = props;

  const inFlowCandidates = candidates.filter((item) => item.inFlow);
  const rosterCandidates = candidates.filter((item) => !item.inFlow);
  const [settingsPeerId, setSettingsPeerId] = useState<NodeId | null>(null);

  const findPartner = (option: NodeConsultCandidateOption): NodeConsultPartnerEntry | undefined => {
    const lower = option.agentName.trim().toLowerCase();
    return partners.find(
      (partner) =>
        partner.key === option.key ||
        partner.agentName.trim().toLowerCase() === lower,
    );
  };
  const isOptionSelected = (option: NodeConsultCandidateOption): boolean => findPartner(option) !== undefined;

  const renderCandidateRow = (
    option: NodeConsultCandidateOption,
  ): ReactElement => {
    const checked = isOptionSelected(option);
    const peerNodeId = option.inFlow ? (findPartner(option)?.targetNodeIds.find((id) => id !== nodeId) ?? null) : null;
    return (
      <div key={option.key} className="flex items-center gap-0.5">
      <button
        type="button"
        role="checkbox"
        {...part('menu-item', { tone: 'neutral', state: { checked } })}
        aria-checked={checked}
        data-testid={`node-can-talk-option-${nodeId}-${option.slug}`}
        onClick={(event): void => {
          event.stopPropagation();
          useFlowGraphStore
            .getState()
            .toggleNodeConsultPartner(nodeId, option.agentName, option.agentId);
        }}
        className={cn(
          'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-2xs transition-colors',
          checked
            ? 'bg-status-accent/12 text-popover-foreground hover:bg-status-accent/18'
            : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
        )}
      >
        <span className="flex min-w-0 items-center gap-2">
          <span
            aria-hidden="true"
            {...part('checkbox', { state: { checked } })}
            className={cn(
              'flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm border transition-colors',
              checked
                ? 'border-status-accent bg-status-accent text-primary-foreground'
                : 'border-border-strong bg-background',
            )}
          >
            {checked ? <Icon name="check" className="h-2.5 w-2.5" /> : null}
          </span>
          <span
            aria-hidden="true"
            style={{ backgroundColor: option.dotColor }}
            className="h-1.5 w-1.5 shrink-0 rounded-full"
          />
          <span className="min-w-0 truncate font-medium">
            {option.agentName}
          </span>
        </span>
        {option.turnBadge !== null ? (
          <span
            {...part('badge', { variant: 'secondary', tone: 'neutral' })}
            className="shrink-0 rounded-sm border border-border bg-secondary px-1.5 py-0.2 text-4xs font-medium text-muted-foreground"
          >
            {option.turnBadge}
          </span>
        ) : (
          <span className="shrink-0 text-4xs text-muted-foreground">
            {option.roleLabel}
          </span>
        )}
      </button>
      {peerNodeId !== null ? (
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          aria-label={t('flowCanvas.talkSettings', { agent: option.agentName })}
          data-testid={`node-can-talk-settings-${nodeId}-${option.slug}`}
          onClick={(event): void => {
            event.stopPropagation();
            setSettingsPeerId(peerNodeId);
          }}
          className="shrink-0 cursor-pointer rounded-sm p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
        >
          <Icon name="sliders-horizontal" className="h-3 w-3" aria-hidden="true" />
        </button>
      ) : null}
      </div>
    );
  };

  const visiblePartners = partners.slice(0, 2);
  const overflowCount = Math.max(0, partners.length - visiblePartners.length);
  const hasHighlightedPartner = partners.some((partner) => partner.highlighted);
  const partnerNamesTooltip = partners
    .map((partner) => partner.agentName)
    .join(', ');

  return (
    <div
      data-testid={`node-can-talk-bar-${nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
      }}
      onDoubleClick={(event): void => {
        event.stopPropagation();
      }}
      className="flex h-[16px] min-w-0 items-center gap-0.5"
    >
      {partners.length > 0 && !compact ? (
        <div className="flex min-w-0 items-center gap-0.5 overflow-hidden">
          <Icon name="message-circle"
            className="h-2.5 w-2.5 shrink-0 text-status-accent/80"
            aria-hidden="true"
          />
          {visiblePartners.map((partner, idx) => (
            <span
              key={partner.key}
              className="inline-flex min-w-0 items-center"
            >
              {idx > 0 ? (
                <span
                  aria-hidden="true"
                  className="pr-0.5 text-4xs text-muted-foreground/60"
                >
                  ,
                </span>
              ) : null}
              <button
                type="button"
                {...part('chip', { tone: 'accent', state: { selected: partner.highlighted } })}
                data-testid={`node-can-talk-partner-${nodeId}-${partner.slug}`}
                data-agent-id={partner.agentId ?? ''}
                data-same-agent-highlight={
                  partner.highlighted ? 'true' : 'false'
                }
                title={t('flowCanvas.canTalkTo', { agent: partner.agentName })}
                onClick={(event): void => {
                  event.stopPropagation();
                  onFocusPartner?.(
                    nodeId,
                    partner.agentId,
                    partner.agentName,
                    partner.targetNodeIds,
                    partner.turnAppearanceCount,
                  );
                }}
                className={cn(
                  'inline-flex h-[15px] min-w-0 cursor-pointer items-center truncate rounded-sm px-0.5 text-3xs leading-none transition-colors',
                  visiblePartners.length === 1 ? 'max-w-[116px]' : 'max-w-[58px]',
                  partner.highlighted
                    ? 'bg-status-accent/15 font-medium text-status-accent ring-1 ring-status-accent/55'
                    : 'text-status-accent/90 hover:bg-status-accent/12 hover:text-status-accent',
                )}
              >
                <span className="min-w-0 truncate">{partner.agentName}</span>
              </button>
            </span>
          ))}
        </div>
      ) : null}

      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          if (!nextOpen) setSettingsPeerId(null);
          onOpenChange?.(nodeId, 'consult', nextOpen);
        }}
        className="shrink-0"
      >
        <PopoverTrigger
          testId={`node-can-talk-trigger-${nodeId}`}
          ariaLabel={t('flowCanvas.configureTalk', { node: nodeLabel })}
          className={
            partners.length === 0
              ? '!border-0 !bg-transparent !shadow-none h-[15px] gap-0.5 px-1 font-mono text-3xs font-normal leading-none text-muted-foreground hover:!bg-accent hover:text-status-accent'
              : compact
                ? cn(
                    '!border-0 !shadow-none h-[15px] gap-0.5 px-1 text-3xs font-normal leading-none tabular-nums',
                    hasHighlightedPartner
                      ? '!bg-status-accent/15 font-medium text-status-accent ring-1 ring-status-accent/55'
                      : '!bg-transparent text-status-accent/90 hover:!bg-status-accent/12 hover:text-status-accent',
                  )
                : '!border-0 !bg-transparent !shadow-none h-[15px] px-0.5 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground/80 hover:!bg-accent hover:text-status-accent'
          }
        >
          {partners.length === 0 ? (
            <>
              <Icon name="message-circle"
                className="h-2.5 w-2.5 shrink-0 text-status-accent/80"
                aria-hidden="true"
              />
              <span>{t('flowCanvas.talkChip')}</span>
            </>
          ) : compact ? (
            <span title={t('flowCanvas.canTalkList', { names: partnerNamesTooltip })}>{t('flowCanvas.talksTo', { n: num(partners.length) })}</span>
          ) : overflowCount > 0 ? (
            <span>{`+${String(overflowCount)}`}</span>
          ) : (
            <Icon name="plus" className="h-2.5 w-2.5" aria-hidden="true" />
          )}
        </PopoverTrigger>
        <PopoverContent
          align={partners.length === 0 ? 'start' : 'end'}
          testId={`node-can-talk-popover-${nodeId}`}
          className={cn('z-50 rounded-xl p-2', settingsPeerId !== null ? 'w-72' : 'w-60')}
        >
          {settingsPeerId !== null ? (
            <TalkLineSettingsPopover fromNodeId={nodeId} toNodeId={settingsPeerId} onBack={(): void => { setSettingsPeerId(null); }} />
          ) : (<>
          <div className="flex items-center justify-between gap-2 border-b border-border px-1.5 pb-1.5">
            <div className="min-w-0">
              <div className="flex items-center gap-1 text-2xs font-semibold text-popover-foreground">
                <Icon name="message-circle"
                  className="h-3 w-3 shrink-0 text-status-accent"
                  aria-hidden="true"
                />
                {/* Not truncated: the hint opens below the word and would be clipped. */}
                <span>{t('flowCanvas.canTalk.before')} <TermHint term="talk-line">{t('flowCanvas.canTalk.word')}</TermHint> {t('flowCanvas.canTalk.after')}</span>
              </div>
              <div className="truncate text-3xs text-muted-foreground">
                {t('flowCanvas.peers', { node: nodeLabel })}
              </div>
            </div>
            {partners.length > 0 ? (
              <button
                type="button"
                {...part('button', { variant: 'ghost', size: 'xs' })}
                data-testid={`node-can-talk-clear-${nodeId}`}
                onClick={(event): void => {
                  event.stopPropagation();
                  useFlowGraphStore
                    .getState()
                    .clearNodeConsultPartners(nodeId);
                }}
                className="shrink-0 cursor-pointer rounded-sm px-1.5 py-0.5 text-3xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
              >
                {t('flowCanvas.clear')}
              </button>
            ) : null}
          </div>

          <div className="prometheon-sidebar-scroll mt-1.5 max-h-52 space-y-1.5 overflow-y-auto pr-0.5">
            {candidates.length === 0 ? (
              <div className="px-2 py-3 text-center text-2xs text-muted-foreground">
                {t('flowCanvas.noPeers')}
              </div>
            ) : (
              <>
                {inFlowCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.inThisFlow')}
                    </div>
                    {inFlowCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
                {rosterCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.roster')}
                    </div>
                    {rosterCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
              </>
            )}
          </div>
          </>)}
        </PopoverContent>
      </Popover>
    </div>
  );
}
