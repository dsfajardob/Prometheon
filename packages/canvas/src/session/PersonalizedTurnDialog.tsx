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
import { X } from 'lucide-react';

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
      return 'No output — exploratory, discussion, or side-effect turn';
    case 'Optional':
      return 'Optional output — may or may not emit an output based on what is done';
    case 'Required':
      return 'Required output — this turn produces a concrete deliverable';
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
        role="dialog"
        aria-modal="true"
        aria-labelledby="personalized-turn-dialog-title"
        data-testid="personalized-turn-dialog"
        className="w-full max-w-xl rounded-xl border border-border bg-popover text-popover-foreground shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-border px-5 py-3.5">
          <div>
            <h2
              id="personalized-turn-dialog-title"
              className="text-sm font-semibold text-popover-foreground"
            >
              {isEditing ? 'Edit personalized turn' : 'Add personalized turn'}
            </h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              Define a custom turn and whether it requires an output, optionally emits one, or emits none.
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            disabled={submitting}
            aria-label="Close turn dialog"
            className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form
          onSubmit={(event) => {
            void handleSubmit(event);
          }}
          className="space-y-4 px-5 py-4"
        >
          <div className="grid grid-cols-3 gap-3">
            <label className="col-span-2 block">
              <span className="text-xs font-medium text-foreground">Title</span>
              <input
                type="text"
                required
                data-testid="turn-dialog-title"
                value={title}
                onChange={(e) => {
                  setTitle(e.target.value);
                }}
                placeholder="e.g. Spike, Implementation, Asset Polish"
                className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
            </label>
            <label className="block">
              <span className="text-xs font-medium text-foreground">Round</span>
              <input
                type="number"
                min={0}
                data-testid="turn-dialog-round"
                value={roundText}
                onChange={(e) => {
                  setRoundText(e.target.value);
                }}
                className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs tabular-nums text-card-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
            </label>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <span className="text-xs font-medium text-foreground">
                Requires
              </span>
              <input
                type="text"
                data-testid="turn-dialog-requires"
                value={requiresText}
                onChange={(e) => {
                  setRequiresText(e.target.value);
                }}
                placeholder="e.g. Cards that left the loop"
                className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
            </label>
            <label className="block">
              <span className="text-xs font-medium text-foreground">
                Loop group label (optional)
              </span>
              <input
                type="text"
                data-testid="turn-dialog-loop-label"
                value={loopLabel}
                onChange={(e) => {
                  setLoopLabel(e.target.value);
                }}
                placeholder="e.g. dev-loop"
                className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
            </label>
          </div>

          <div className="space-y-2">
            <span className="text-xs font-medium text-foreground">
              Output expectation
            </span>
            <div className="grid grid-cols-3 gap-2">
              {ALL_TURN_OUTPUT_REQUIREMENTS.map((req) => {
                const active = requirement === req;
                return (
                  <button
                    key={req}
                    type="button"
                    data-testid={`turn-dialog-req-${req}`}
                    onClick={() => {
                      setRequirement(req);
                    }}
                    className={
                      active
                        ? 'rounded-lg border border-status-success/60 bg-status-success/10 px-3 py-2 text-left'
                        : 'rounded-lg border border-border bg-card px-3 py-2 text-left hover:border-border-strong'
                    }
                  >
                    <div className="text-xs font-medium text-card-foreground">
                      {req}
                    </div>
                    <div className="mt-0.5 text-[10px] leading-snug text-muted-foreground">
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
                <span className="text-xs font-medium text-foreground">
                  Output kind
                </span>
                <select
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
                  className="mt-1 w-full rounded-lg border border-input bg-card px-2.5 py-2 text-xs text-card-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                >
                  {ALL_OUTPUT_KINDS.map((kind) => (
                    <option key={kind} value={kind}>
                      {kind}
                    </option>
                  ))}
                </select>
              </label>
              <label className="col-span-2 block">
                <span className="text-xs font-medium text-foreground">
                  Expected output description
                </span>
                <input
                  type="text"
                  data-testid="turn-dialog-output-desc"
                  value={outputDesc}
                  onChange={(e) => {
                    setOutputDesc(e.target.value);
                  }}
                  placeholder="Describe what output may be produced"
                  className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                />
              </label>
            </div>
          ) : null}

          <label className="flex items-center gap-2 rounded-lg border border-border bg-muted/60 px-3 py-2 text-xs text-secondary-foreground">
            <input
              type="checkbox"
              data-testid="turn-dialog-human-gate"
              checked={humanGate}
              onChange={(e) => {
                setHumanGate(e.target.checked);
              }}
              className="h-3.5 w-3.5 rounded border-input bg-card accent-primary"
            />
            <span>
              Human in the loop gate (pauses for user decision in Home &rarr; Needs you)
            </span>
          </label>

          {!isEditing ? (
            <div className="space-y-2">
              <span className="text-xs font-medium text-foreground">
                Assigned agents
              </span>
              <div className="flex flex-wrap gap-1.5">
                {agents.map((agent) => {
                  const selected = selectedAgents.includes(agent.name);
                  return (
                    <button
                      key={agent.id}
                      type="button"
                      onClick={() => {
                        toggleAgentName(agent.name);
                      }}
                      className={
                        selected
                          ? 'rounded-md border border-status-success/60 bg-status-success/12 px-2.5 py-1 text-[11px] font-medium text-status-success'
                          : 'rounded-md border border-border bg-card px-2.5 py-1 text-[11px] text-muted-foreground hover:border-border-strong hover:text-foreground'
                      }
                    >
                      {agent.name}
                    </button>
                  );
                })}
                {selectedAgents
                  .filter((name) => !agents.some((a) => a.name === name))
                  .map((custom) => (
                    <button
                      key={custom}
                      type="button"
                      onClick={() => {
                        toggleAgentName(custom);
                      }}
                      className="rounded-md border border-status-success/60 bg-status-success/12 px-2.5 py-1 text-[11px] font-medium text-status-success"
                    >
                      {custom} ×
                    </button>
                  ))}
              </div>
              <div className="flex gap-2">
                <input
                  type="text"
                  value={customAgentName}
                  onChange={(e) => {
                    setCustomAgentName(e.target.value);
                  }}
                  placeholder="Add custom agent name..."
                  className="flex-1 rounded-lg border border-input bg-card px-3 py-1.5 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
                />
                <button
                  type="button"
                  onClick={addCustomAgent}
                  className="rounded-lg border border-border bg-secondary px-3 py-1.5 text-xs font-medium text-secondary-foreground hover:bg-accent hover:text-accent-foreground"
                >
                  Add agent
                </button>
              </div>
            </div>
          ) : null}

          <div className="flex items-center justify-end gap-2 border-t border-border pt-3">
            <button
              type="button"
              onClick={onClose}
              disabled={submitting}
              className="rounded-lg border border-border bg-secondary px-3.5 py-1.5 text-xs font-medium text-secondary-foreground hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
            >
              Cancel
            </button>
            <button
              type="submit"
              data-testid="turn-dialog-submit"
              disabled={submitting || title.trim().length === 0}
              className="rounded-lg bg-primary-solid px-4 py-1.5 text-xs font-semibold text-primary-solid-foreground transition-opacity hover:opacity-90 disabled:opacity-40"
            >
              {isEditing ? 'Save turn' : 'Add turn'}
            </button>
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
