import { useState } from 'react';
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
      data-testid="personalized-turn-dialog"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4"
    >
      <div className="w-full max-w-xl rounded-xl border border-zinc-800 bg-[#121215] shadow-2xl">
        <div className="flex items-center justify-between border-b border-zinc-800 px-5 py-3.5">
          <div>
            <h2 className="text-sm font-semibold text-zinc-100">
              {isEditing ? 'Edit personalized turn' : 'Add personalized turn'}
            </h2>
            <p className="mt-0.5 text-xs text-zinc-500">
              Define a custom turn and whether it requires an output, optionally emits one, or emits none.
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close turn dialog"
            className="rounded-md p-1 text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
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
              <span className="text-xs font-medium text-zinc-300">Title</span>
              <input
                type="text"
                required
                data-testid="turn-dialog-title"
                value={title}
                onChange={(e) => {
                  setTitle(e.target.value);
                }}
                placeholder="e.g. Spike, Implementation, Asset Polish"
                className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
              />
            </label>
            <label className="block">
              <span className="text-xs font-medium text-zinc-300">Round</span>
              <input
                type="number"
                min={0}
                data-testid="turn-dialog-round"
                value={roundText}
                onChange={(e) => {
                  setRoundText(e.target.value);
                }}
                className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 focus:border-zinc-600 focus:outline-none"
              />
            </label>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <span className="text-xs font-medium text-zinc-300">Requires</span>
              <input
                type="text"
                data-testid="turn-dialog-requires"
                value={requiresText}
                onChange={(e) => {
                  setRequiresText(e.target.value);
                }}
                placeholder="e.g. Cards that left the loop"
                className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
              />
            </label>
            <label className="block">
              <span className="text-xs font-medium text-zinc-300">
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
                className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
              />
            </label>
          </div>

          <div className="space-y-2">
            <span className="text-xs font-medium text-zinc-300">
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
                        ? 'rounded-lg border border-emerald-500/60 bg-emerald-500/10 px-3 py-2 text-left'
                        : 'rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-left hover:border-zinc-700'
                    }
                  >
                    <div className="text-xs font-medium text-zinc-100">{req}</div>
                    <div className="mt-0.5 text-[10px] leading-snug text-zinc-400">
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
                <span className="text-xs font-medium text-zinc-300">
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
                  className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-2 text-xs text-zinc-100 focus:border-zinc-600 focus:outline-none"
                >
                  {ALL_OUTPUT_KINDS.map((kind) => (
                    <option key={kind} value={kind}>
                      {kind}
                    </option>
                  ))}
                </select>
              </label>
              <label className="col-span-2 block">
                <span className="text-xs font-medium text-zinc-300">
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
                  className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
                />
              </label>
            </div>
          ) : null}

          <label className="flex items-center gap-2 rounded-lg border border-zinc-800/80 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-300">
            <input
              type="checkbox"
              data-testid="turn-dialog-human-gate"
              checked={humanGate}
              onChange={(e) => {
                setHumanGate(e.target.checked);
              }}
              className="h-3.5 w-3.5 rounded border-zinc-700 bg-zinc-900 accent-emerald-500"
            />
            <span>
              Human in the loop gate (pauses for user decision in Home &rarr; Needs you)
            </span>
          </label>

          {!isEditing ? (
            <div className="space-y-2">
              <span className="text-xs font-medium text-zinc-300">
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
                          ? 'rounded-md border border-emerald-500/60 bg-emerald-500/15 px-2.5 py-1 text-[11px] font-medium text-emerald-200'
                          : 'rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1 text-[11px] text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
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
                      className="rounded-md border border-emerald-500/60 bg-emerald-500/15 px-2.5 py-1 text-[11px] font-medium text-emerald-200"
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
                  className="flex-1 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
                />
                <button
                  type="button"
                  onClick={addCustomAgent}
                  className="rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-800"
                >
                  Add agent
                </button>
              </div>
            </div>
          ) : null}

          <div className="flex items-center justify-end gap-2 border-t border-zinc-800 pt-3">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-zinc-800 bg-zinc-900 px-3.5 py-1.5 text-xs font-medium text-zinc-300 hover:bg-zinc-800"
            >
              Cancel
            </button>
            <button
              type="submit"
              data-testid="turn-dialog-submit"
              disabled={submitting || title.trim().length === 0}
              className="rounded-lg bg-zinc-100 px-4 py-1.5 text-xs font-semibold text-zinc-950 transition-opacity hover:bg-white disabled:opacity-40"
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
