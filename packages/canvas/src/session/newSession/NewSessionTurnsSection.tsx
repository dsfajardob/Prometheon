import type { ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  ALL_TURN_OUTPUT_REQUIREMENTS,
} from '@prometheon/contracts';
import type { AgentProfile } from '@prometheon/contracts';
import {
  Button,
  FIELD_CLASS,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  SectionHeading,
  TermHint,
  part,
  useI18n,
} from '@prometheon/ui';
import { RemovedModelWarnings } from '../../settings/ModelsCatalogSettings';
import type { EditableTurnDraft } from './newSessionHelpers';

export interface NewSessionTurnsSectionProps {
  readonly turns: readonly EditableTurnDraft[];
  readonly agents: readonly AgentProfile[];
  readonly onAddTurn: () => void;
  readonly onUpdateTurn: (key: string, patch: Partial<EditableTurnDraft>) => void;
  readonly onRemoveTurn: (key: string) => void;
  readonly onToggleTurnAgent: (turnKey: string, agentName: string) => void;
}

export function NewSessionTurnsSection(props: NewSessionTurnsSectionProps): ReactElement {
  const { turns, agents, onAddTurn, onUpdateTurn, onRemoveTurn, onToggleTurnAgent } = props;
  const { t: tr } = useI18n();

  return (
    <section className="space-y-1">
      <SectionHeading
        title={tr('palette.kind.turn')}
        count={turns.length}
        actions={
          <Button
            variant="ghost"
            size="sm"
            testId="new-session-add-turn"
            onClick={onAddTurn}
          >
            <Icon name="plus" />
            {tr('session.addTurn')}
          </Button>
        }
      />
      <RemovedModelWarnings agents={agents.filter((a) => turns.some((t) => t.agentNames.includes(a.name)))} />

      <div>
        {turns.map((turn, idx) => (
          <div
            key={turn.key}
            data-testid={`new-session-turn-draft-${String(idx)}`}
            className="space-y-2 border-t border-border py-3 first:border-t-0 first:pt-1"
          >
            <div className="grid grid-cols-1 items-center gap-2 sm:grid-cols-12">
              <input
                {...part('field')}
                type="text"
                value={turn.title}
                aria-label={tr('newSession.turnTitle')}
                onChange={(e) => { onUpdateTurn(turn.key, { title: e.target.value }); }}
                placeholder={tr('newSession.turnTitle')}
                className={`${FIELD_CLASS} font-medium sm:col-span-4`}
              />
              <select
                {...part('field')}
                value={turn.requirement}
                aria-label={tr('newSession.outputRequirementFor', { turn: turn.title })}
                onChange={(e) => {
                  const found = ALL_TURN_OUTPUT_REQUIREMENTS.find((r) => r === e.target.value);
                  if (found !== undefined) onUpdateTurn(turn.key, { requirement: found });
                }}
                className={`${FIELD_CLASS} px-2 sm:col-span-3`}
              >
                {ALL_TURN_OUTPUT_REQUIREMENTS.map((req) => (
                  <option key={req} value={req}>
                    {tr('newSession.outputRequirement', { requirement: tr(`newSession.requirement.${req}`) })}
                  </option>
                ))}
              </select>
              {turn.requirement !== 'None' ? (
                <select
                  {...part('field')}
                  value={turn.expectedKind}
                  aria-label={tr('newSession.outputKindFor', { turn: turn.title })}
                  onChange={(e) => {
                    const found = ALL_OUTPUT_KINDS.find((k) => k === e.target.value);
                    if (found !== undefined) onUpdateTurn(turn.key, { expectedKind: found });
                  }}
                  className={`${FIELD_CLASS} px-2 sm:col-span-2`}
                >
                  {ALL_OUTPUT_KINDS.map((kind) => (
                    <option key={kind} value={kind}>
                      {kind}
                    </option>
                  ))}
                </select>
              ) : (
                <span className="text-2xs text-muted-foreground sm:col-span-2">
                  {tr('newSession.noOutput')}
                </span>
              )}
              <label className="flex items-center gap-1.5 text-2xs text-muted-foreground sm:col-span-2">
                <input
                  {...part('checkbox', { state: { checked: turn.humanGate } })}
                  type="checkbox"
                  checked={turn.humanGate}
                  onChange={(e) => { onUpdateTurn(turn.key, { humanGate: e.target.checked }); }}
                  className="size-3 accent-primary"
                />
                {/* Only the first row explains the word; the repeats below stay plain. */}
                {idx === 0 ? <TermHint term="gate">{tr('newSession.humanGate')}</TermHint> : tr('newSession.humanGate')}
              </label>
              <div className="flex justify-end sm:col-span-1">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  onClick={() => { onRemoveTurn(turn.key); }}
                  ariaLabel={tr('ui.attachment.remove', { name: turn.title })}
                  className="hover:text-status-error"
                >
                  <Icon name="trash-2" />
                </Button>
              </div>
            </div>

            <div className="grid grid-cols-1 gap-2 sm:grid-cols-12">
              <input
                {...part('field')}
                type="text"
                value={turn.requires}
                aria-label={tr('turn.meta.requires')}
                onChange={(e) => { onUpdateTurn(turn.key, { requires: e.target.value }); }}
                placeholder={`${tr('turn.meta.requires')}...`}
                className={`${FIELD_CLASS} sm:col-span-4`}
              />
              <input
                {...part('field')}
                type="text"
                value={turn.outputDescription}
                aria-label={tr('newSession.outputNote')}
                onChange={(e) => { onUpdateTurn(turn.key, { outputDescription: e.target.value }); }}
                placeholder={`${tr('newSession.outputNote')}...`}
                className={`${FIELD_CLASS} sm:col-span-5`}
              />
              <input
                {...part('field')}
                type="text"
                value={turn.loopLabel}
                aria-label={tr('newSession.loopLabel')}
                onChange={(e) => { onUpdateTurn(turn.key, { loopLabel: e.target.value }); }}
                placeholder={tr('newSession.loopLabelOptional')}
                className={`${FIELD_CLASS} sm:col-span-3`}
              />
            </div>

            {agents.length > 0 || turn.agentNames.length > 0 ? (
              <div
                role="group"
                aria-label={tr('newSession.agentsFor', { turn: turn.title })}
                className="flex flex-wrap items-center gap-1.5"
              >
                {turn.agentNames.map((agentName) => (
                  <span
                    key={agentName}
                    className="inline-flex items-center gap-1 rounded-sm bg-primary/14 py-0.5 pr-1 pl-2 text-2xs font-medium text-foreground"
                  >
                    <span>{agentName}</span>
                    <button
                      {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                      type="button"
                      aria-label={tr('newSession.removeAgent', { agent: agentName, turn: turn.title })}
                      onClick={() => { onToggleTurnAgent(turn.key, agentName); }}
                      className="inline-flex size-3.5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground transition-colors hover:bg-primary/20 hover:text-foreground"
                    >
                      <Icon name="x" className="size-2.5" aria-hidden="true" />
                    </button>
                  </span>
                ))}
                {agents.length > 0 ? (
                  <Popover>
                    <PopoverTrigger
                      variant="ghost"
                      ariaLabel={tr('newSession.addAgentTo', { turn: turn.title })}
                      testId={`new-session-turn-add-agent-${String(idx)}`}
                      className="h-6 gap-1 rounded-sm px-2 text-2xs text-muted-foreground hover:bg-accent hover:text-foreground"
                    >
                      <Icon name="plus" className="size-3" aria-hidden="true" />
                      <span>{tr('newSession.addAgent')}</span>
                    </PopoverTrigger>
                    <PopoverContent
                      align="start"
                      className="z-50 max-h-52 w-52 overflow-y-auto p-1"
                    >
                      {agents.map((agent) => {
                        const selected = turn.agentNames.includes(agent.name);
                        return (
                          <button
                            {...part('menu-item', { state: { checked: selected } })}
                            key={agent.id}
                            type="button"
                            aria-pressed={selected}
                            onClick={() => { onToggleTurnAgent(turn.key, agent.name); }}
                            className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1 text-left text-xs text-popover-foreground transition-colors hover:bg-accent"
                          >
                            <span className="truncate">{agent.name}</span>
                            {selected ? (
                              <Icon name="check" className="size-3.5 shrink-0 text-primary" aria-hidden="true" />
                            ) : null}
                          </button>
                        );
                      })}
                    </PopoverContent>
                  </Popover>
                ) : null}
              </div>
            ) : null}
          </div>
        ))}
      </div>
    </section>
  );
}
