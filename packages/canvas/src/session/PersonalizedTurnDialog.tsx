import { useEffect, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  ALL_TURN_OUTPUT_REQUIREMENTS,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  CreateSessionTurnInput,
  OutputKind,
  SessionTurn,
  TurnOutputRequirement,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import { Button, FIELD_CLASS, Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { useSessionStore } from '@prometheon/domain';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

const LABEL_CLASS = 'text-xs font-medium text-muted-foreground';

const AGENT_CHIP_SELECTED =
  'rounded-sm bg-primary/14 px-2 py-0.5 text-2xs font-medium text-foreground transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

const AGENT_CHIP_IDLE =
  'rounded-sm px-2 py-0.5 text-2xs text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

export interface PersonalizedTurnDialogProps {
  readonly isOpen: boolean;
  readonly mode: 'create' | 'edit';
  readonly initialTurn?: SessionTurn | null | undefined;
  readonly defaultRound: number;
  readonly agents: readonly AgentProfile[];
  readonly onClose: () => void;
  readonly onCreateTurn: (input: CreateSessionTurnInput) => Promise<void> | void;
  readonly onUpdateTurn?:
    | ((turnId: string, req: UpdateSessionTurnRequest) => Promise<void> | void)
    | undefined;
}

function requirementDescription(req: TurnOutputRequirement): string {
  switch (req) {
    case 'None':
      return tr('turnDialog.req.none');
    case 'Optional':
      return tr('turnDialog.req.optional');
    case 'Required':
      return tr('turnDialog.req.required');
    default: {
      const unreachable: never = req;
      return unreachable;
    }
  }
}

function PersonalizedTurnDialogBody(
  props: Omit<PersonalizedTurnDialogProps, 'isOpen'>,
): ReactElement {
  const {
    mode,
    initialTurn,
    defaultRound,
    agents,
    onClose,
    onCreateTurn,
    onUpdateTurn,
  } = props;
  useI18n();

  const isEditing =
    mode === 'edit' && initialTurn !== null && initialTurn !== undefined;

  const [title, setTitle] = useState<string>(
    isEditing ? initialTurn.title : '',
  );
  const [roundText, setRoundText] = useState<string>(
    String(isEditing ? initialTurn.round : defaultRound),
  );
  const [requiresText, setRequiresText] = useState<string>(
    isEditing ? initialTurn.requires : 'Previous turn completed',
  );
  const [requirement, setRequirement] = useState<TurnOutputRequirement>(
    isEditing ? initialTurn.output_spec.requirement : 'Optional',
  );
  const [expectedKind, setExpectedKind] = useState<OutputKind>(
    isEditing ? (initialTurn.output_spec.expected_kind ?? 'Text') : 'Text',
  );
  const [outputDesc, setOutputDesc] = useState<string>(
    isEditing ? initialTurn.output_spec.description : '',
  );
  const [humanGate, setHumanGate] = useState<boolean>(
    isEditing ? initialTurn.human_gate : false,
  );
  const editedTurnId = isEditing ? initialTurn.id : null;
  const waitIsOpen = useSessionStore((state) =>
    editedTurnId !== null && (state.gates ?? []).some((g) => g.turn_id === editedTurnId && g.kind === 'pre_turn_wait_for_me'),
  );
  const [loopLabel, setLoopLabel] = useState<string>(
    isEditing ? (initialTurn.loop_label ?? '') : '',
  );
  const [selectedAgents, setSelectedAgents] = useState<readonly string[]>(() =>
    isEditing ? initialTurn.agents.map((a) => a.agent_name) : [],
  );
  const [customAgentName, setCustomAgentName] = useState<string>('');
  const [submitting, setSubmitting] = useState<boolean>(false);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape' && !submitting) {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [onClose, submitting]);

  const toggleAgentName = (name: string): void => {
    setSelectedAgents((prev) =>
      prev.includes(name)
        ? prev.filter((item) => item !== name)
        : [...prev, name],
    );
  };

  const addCustomAgent = (): void => {
    const trimmed = customAgentName.trim();
    if (trimmed.length === 0) {
      return;
    }
    if (!selectedAgents.includes(trimmed)) {
      setSelectedAgents((prev) => [...prev, trimmed]);
    }
    setCustomAgentName('');
  };

  const handleSubmit = async (
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> => {
    event.preventDefault();
    const trimmedTitle = title.trim();
    if (trimmedTitle.length === 0 || submitting) {
      return;
    }
    const parsedRound = Number.parseInt(roundText, 10);
    const round =
      Number.isFinite(parsedRound) && parsedRound >= 0 ? parsedRound : 1;
    const trimmedLoop = loopLabel.trim();

    setSubmitting(true);
    try {
      if (isEditing && onUpdateTurn !== undefined) {
        const req: UpdateSessionTurnRequest = {
          title: trimmedTitle,
          round,
          requires: requiresText.trim(),
          output_spec: {
            requirement,
            expected_kind: requirement === 'None' ? null : expectedKind,
            description:
              requirement === 'None'
                ? outputDesc.trim() || 'No output required'
                : outputDesc.trim(),
          },
          human_gate: humanGate,
          loop_label: trimmedLoop.length > 0 ? trimmedLoop : null,
        };
        await onUpdateTurn(initialTurn.id, req);
      } else {
        const input: CreateSessionTurnInput = {
          title: trimmedTitle,
          round,
          requires:
            requiresText.trim().length > 0
              ? requiresText.trim()
              : 'Workspace ready',
          output_spec: {
            requirement,
            expected_kind: requirement === 'None' ? null : expectedKind,
            description:
              requirement === 'None'
                ? outputDesc.trim() || 'No output expected'
                : outputDesc.trim(),
          },
          human_gate: humanGate,
          loop_label: trimmedLoop.length > 0 ? trimmedLoop : null,
          agent_names: [...selectedAgents],
        };
        await onCreateTurn(input);
      }
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
      onClick={(event): void => {
        if (event.target === event.currentTarget && !submitting) {
          onClose();
        }
      }}
    >
      <div
        {...part('dialog', { state: 'open' })}
        role="dialog"
        aria-modal="true"
        aria-labelledby="personalized-turn-dialog-title"
        data-testid="personalized-turn-dialog"
        className="flex max-h-[90vh] w-full max-w-xl flex-col rounded-xl border border-border bg-popover text-popover-foreground shadow-pop"
      >
        <div className="flex items-start justify-between gap-4 border-b border-border px-5 py-4">
          <div>
            <h2
              id="personalized-turn-dialog-title"
              className="text-sm font-semibold tracking-tight text-popover-foreground"
            >
              {tr(isEditing ? 'turnDialog.editTitle' : 'turnDialog.addTitle')}
            </h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {tr('turnDialog.subtitle')}
            </p>
          </div>
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={onClose}
            disabled={submitting}
            ariaLabel={tr('turnDialog.close')}
          >
            <Icon name="x" className="size-4" />
          </Button>
        </div>

        <form
          onSubmit={(event) => {
            void handleSubmit(event);
          }}
          className="flex min-h-0 flex-1 flex-col"
        >
          <div className="flex-1 space-y-5 overflow-y-auto px-5 py-5">
          <div className="grid grid-cols-3 gap-3">
            <label className="col-span-2 block">
              <span className={LABEL_CLASS}>{tr('cardEdit.title')}</span>
              <input
                {...part('field')}
                type="text"
                required
                data-testid="turn-dialog-title"
                value={title}
                onChange={(e) => {
                  setTitle(e.target.value);
                }}
                placeholder={tr('turnDialog.titlePlaceholder')}
                className={`${FIELD_CLASS} mt-1 w-full`}
              />
            </label>
            <label className="block">
              <span className={LABEL_CLASS}>{tr('turnDialog.round')}</span>
              <input
                {...part('field')}
                type="number"
                min={0}
                data-testid="turn-dialog-round"
                value={roundText}
                onChange={(e) => {
                  setRoundText(e.target.value);
                }}
                className={`${FIELD_CLASS} mt-1 w-full tabular-nums`}
              />
            </label>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <span className={LABEL_CLASS}>
                {tr('turnDialog.requires')}
              </span>
              <input
                {...part('field')}
                type="text"
                data-testid="turn-dialog-requires"
                value={requiresText}
                onChange={(e) => {
                  setRequiresText(e.target.value);
                }}
                placeholder={tr('turnDialog.requiresPlaceholder')}
                className={`${FIELD_CLASS} mt-1 w-full`}
              />
            </label>
            <label className="block">
              <span className={LABEL_CLASS}>
                {tr('turnDialog.loopLabel')}
              </span>
              <input
                {...part('field')}
                type="text"
                data-testid="turn-dialog-loop-label"
                value={loopLabel}
                onChange={(e) => {
                  setLoopLabel(e.target.value);
                }}
                placeholder={tr('turnDialog.loopPlaceholder')}
                className={`${FIELD_CLASS} mt-1 w-full`}
              />
            </label>
          </div>

          <div className="space-y-2">
            <span className={LABEL_CLASS}>
              {tr('turnDialog.outputExpectation')}
            </span>
            <div className="grid grid-cols-3 gap-2">
              {ALL_TURN_OUTPUT_REQUIREMENTS.map((req) => {
                const active = requirement === req;
                return (
                  <button
                    {...part('toggle-item', { state: { pressed: active } })}
                    key={req}
                    type="button"
                    data-testid={`turn-dialog-req-${req}`}
                    aria-pressed={active}
                    onClick={() => {
                      setRequirement(req);
                    }}
                    className={
                      active
                        ? 'rounded-md bg-primary/14 px-3 py-2 text-left ring-1 ring-primary/40 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                        : 'rounded-md bg-secondary/60 px-3 py-2 text-left transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                    }
                  >
                    <div className="text-xs font-medium text-foreground">
                      {tr(`turnDialog.reqName.${req}`)}
                    </div>
                    <div className="mt-0.5 text-2xs leading-snug text-muted-foreground">
                      {requirementDescription(req)}
                    </div>
                  </button>
                );
              })}
            </div>
          </div>

          {requirement !== 'None' ? (
            <div className="grid grid-cols-3 gap-3">
              <label className="block">
                <span className={LABEL_CLASS}>
                  {tr('turnDialog.outputKind')}
                </span>
                <select
                  {...part('field')}
                  data-testid="turn-dialog-output-kind"
                  value={expectedKind}
                  onChange={(e) => {
                    const found = ALL_OUTPUT_KINDS.find(
                      (k) => k === e.target.value,
                    );
                    if (found !== undefined) {
                      setExpectedKind(found);
                    }
                  }}
                  className={`${FIELD_CLASS} mt-1 w-full`}
                >
                  {ALL_OUTPUT_KINDS.map((kind) => (
                    <option key={kind} value={kind}>
                      {kind}
                    </option>
                  ))}
                </select>
              </label>
              <label className="col-span-2 block">
                <span className={LABEL_CLASS}>
                  {tr('turnDialog.outputDesc')}
                </span>
                <input
                  {...part('field')}
                  type="text"
                  data-testid="turn-dialog-output-desc"
                  value={outputDesc}
                  onChange={(e) => {
                    setOutputDesc(e.target.value);
                  }}
                  placeholder={tr('turnDialog.outputDescPlaceholder')}
                  className={`${FIELD_CLASS} mt-1 w-full`}
                />
              </label>
            </div>
          ) : null}

          <label className="flex items-center gap-2 text-xs text-secondary-foreground">
            <input
              {...part('checkbox', { state: { checked: humanGate } })}
              type="checkbox"
              data-testid="turn-dialog-wait-for-me"
              checked={humanGate}
              onChange={(e) => {
                setHumanGate(e.target.checked);
              }}
              className="size-3.5 accent-primary"
            />
            <span>
              {tr('turnDialog.waitForMe')}
            </span>
          </label>
          {waitIsOpen && !humanGate ? (
            <p role="status" data-testid="turn-dialog-open-wait" className="text-xs text-muted-foreground">
              {tr('turnDialog.waitOpen')}
            </p>
          ) : null}

          {!isEditing ? (
            <div className="space-y-2">
              <span className={LABEL_CLASS}>
                {tr('turnDialog.agents')}
              </span>
              <div className="flex flex-wrap gap-1.5">
                {agents.map((agent) => {
                  const selected = selectedAgents.includes(agent.name);
                  return (
                    <button
                      {...part('chip', { state: { selected } })}
                      key={agent.id}
                      type="button"
                      onClick={() => {
                        toggleAgentName(agent.name);
                      }}
                      aria-pressed={selected}
                      className={selected ? AGENT_CHIP_SELECTED : AGENT_CHIP_IDLE}
                    >
                      {agent.name}
                    </button>
                  );
                })}
                {selectedAgents
                  .filter((name) => !agents.some((a) => a.name === name))
                  .map((custom) => (
                    <button
                      {...part('chip', { state: { selected: true } })}
                      key={custom}
                      type="button"
                      onClick={() => {
                        toggleAgentName(custom);
                      }}
                      aria-pressed={true}
                      className={AGENT_CHIP_SELECTED}
                    >
                      {custom} ×
                    </button>
                  ))}
              </div>
              <div className="flex gap-2">
                <input
                  {...part('field')}
                  type="text"
                  value={customAgentName}
                  onChange={(e) => {
                    setCustomAgentName(e.target.value);
                  }}
                  placeholder={tr('turnDialog.customPlaceholder')}
                  aria-label={tr('turnDialog.customLabel')}
                  className={`${FIELD_CLASS} flex-1`}
                />
                <Button variant="secondary" onClick={addCustomAgent}>
                  {tr('turnDialog.addAgent')}
                </Button>
              </div>
            </div>
          ) : null}
          </div>

          <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
            <Button variant="ghost" onClick={onClose} disabled={submitting}>
              {tr('ui.common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              testId="turn-dialog-submit"
              disabled={submitting || title.trim().length === 0}
            >
              {tr(isEditing ? 'turnDialog.save' : 'turnDialog.add')}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}

export function PersonalizedTurnDialog(
  props: PersonalizedTurnDialogProps,
): ReactElement | null {
  const { isOpen, ...rest } = props;
  if (!isOpen) {
    return null;
  }
  const instanceKey = `${rest.mode}-${rest.initialTurn?.id ?? 'new'}-${String(rest.defaultRound)}`;
  return <PersonalizedTurnDialogBody key={instanceKey} {...rest} />;
}
