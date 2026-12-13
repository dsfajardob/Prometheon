import { useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  ALL_TURN_OUTPUT_REQUIREMENTS,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  CreateSessionRequest,
  CreateSessionTurnInput,
  OutputKind,
  Project,
  ProjectId,
  Session,
  TurnOutputRequirement,
} from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { Plus, Trash2, X, Zap } from 'lucide-react';

export interface NewSessionModalProps {
  readonly isOpen: boolean;
  readonly projects: readonly Project[];
  readonly defaultProjectId?: ProjectId | null | undefined;
  readonly agents: readonly AgentProfile[];
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly onClose: () => void;
  readonly onCreated: (session: Session) => void;
}

type TurnPresetKey = 'software-team' | 'discovery-optional' | 'custom';

interface EditableTurnDraft {
  readonly key: string;
  readonly title: string;
  readonly round: number;
  readonly requires: string;
  readonly requirement: TurnOutputRequirement;
  readonly expectedKind: OutputKind;
  readonly outputDescription: string;
  readonly humanGate: boolean;
  readonly loopLabel: string;
  readonly agentNames: readonly string[];
}

function buildPresetDrafts(preset: TurnPresetKey): readonly EditableTurnDraft[] {
  switch (preset) {
    case 'software-team':
      return [
        {
          key: 'draft-1',
          title: '1 Spec',
          round: 0,
          requires: 'Project workspace brief',
          requirement: 'Required',
          expectedKind: 'Text',
          outputDescription: 'Structured feature specification',
          humanGate: false,
          loopLabel: '',
          agentNames: ['PM', 'Architect'],
        },
        {
          key: 'draft-2',
          title: '2 Planning',
          round: 0,
          requires: '1 Spec',
          requirement: 'Required',
          expectedKind: 'Data',
          outputDescription: 'Dependency-ordered card breakdown',
          humanGate: false,
          loopLabel: '',
          agentNames: ['Architect'],
        },
        {
          key: 'draft-3',
          title: '3 Implementation',
          round: 1,
          requires: '2 Planning',
          requirement: 'Required',
          expectedKind: 'Code',
          outputDescription: 'Implementation commits & unit tests',
          humanGate: false,
          loopLabel: 'dev-loop',
          agentNames: ['Backend Dev', 'Frontend Dev', 'QA'],
        },
        {
          key: 'draft-4',
          title: '4 Review',
          round: 1,
          requires: '3 Implementation',
          requirement: 'Optional',
          expectedKind: 'Verdict',
          outputDescription: 'Human sign-off or revision notes',
          humanGate: true,
          loopLabel: '',
          agentNames: ['QA'],
        },
        {
          key: 'draft-5',
          title: '5 Integration',
          round: 1,
          requires: '4 Review',
          requirement: 'Required',
          expectedKind: 'Code',
          outputDescription: 'Merge verified round branch',
          humanGate: false,
          loopLabel: 'dev-loop',
          agentNames: ['Orchestrator'],
        },
      ];
    case 'discovery-optional':
      return [
        {
          key: 'disc-1',
          title: 'Workspace Exploration',
          round: 1,
          requires: 'Project workspace brief',
          requirement: 'None',
          expectedKind: 'Text',
          outputDescription: 'Silent code & architecture exploration',
          humanGate: false,
          loopLabel: '',
          agentNames: ['Architect'],
        },
        {
          key: 'disc-2',
          title: 'Spike & Visual Prototype',
          round: 1,
          requires: 'Workspace Exploration',
          requirement: 'Optional',
          expectedKind: 'Asset',
          outputDescription: 'Emit mockups or code spike only if needed',
          humanGate: false,
          loopLabel: '',
          agentNames: ['Frontend Dev', 'Concept Artist'],
        },
        {
          key: 'disc-3',
          title: 'Deliverable Build',
          round: 1,
          requires: 'Spike & Visual Prototype',
          requirement: 'Required',
          expectedKind: 'Code',
          outputDescription: 'Final tested implementation',
          humanGate: false,
          loopLabel: 'dev-loop',
          agentNames: ['Backend Dev', 'QA'],
        },
      ];
    case 'custom':
      return [
        {
          key: 'custom-1',
          title: 'Turn 1',
          round: 1,
          requires: 'Session brief',
          requirement: 'Optional',
          expectedKind: 'Text',
          outputDescription: 'Optional turn output based on what is done',
          humanGate: false,
          loopLabel: '',
          agentNames: [],
        },
      ];
    default: {
      const unreachable: never = preset;
      return unreachable;
    }
  }
}

function NewSessionModalBody(
  props: Omit<NewSessionModalProps, 'isOpen'>,
): ReactElement {
  const {
    projects,
    defaultProjectId,
    agents,
    spec003Client,
    onClose,
    onCreated,
  } = props;

  const [projectId, setProjectId] = useState<string>(
    defaultProjectId ?? projects[0]?.id ?? '',
  );
  const [title, setTitle] = useState<string>('');
  const [brief, setBrief] = useState<string>('');
  const [yoloEnabled, setYoloEnabled] = useState<boolean>(false);
  const [preset, setPreset] = useState<TurnPresetKey>('discovery-optional');
  const [turns, setTurns] = useState<readonly EditableTurnDraft[]>(() =>
    buildPresetDrafts('discovery-optional'),
  );
  const [submitting, setSubmitting] = useState<boolean>(false);

  const handleSelectPreset = (nextPreset: TurnPresetKey): void => {
    setPreset(nextPreset);
    setTurns(buildPresetDrafts(nextPreset));
  };

  const updateDraft = (
    key: string,
    patch: Partial<EditableTurnDraft>,
  ): void => {
    setTurns((prev) =>
      prev.map((item) => (item.key === key ? { ...item, ...patch } : item)),
    );
  };

  const addDraftTurn = (): void => {
    const nextIndex = turns.length + 1;
    const prevTitle = turns[turns.length - 1]?.title ?? 'Session brief';
    setTurns((prev) => [
      ...prev,
      {
        key: `turn-${String(Date.now())}-${String(nextIndex)}`,
        title: `Turn ${String(nextIndex)}`,
        round: 1,
        requires: prevTitle,
        requirement: 'Optional',
        expectedKind: 'Text',
        outputDescription: 'Optional output based on what is done',
        humanGate: false,
        loopLabel: '',
        agentNames: [],
      },
    ]);
  };

  const removeDraftTurn = (key: string): void => {
    setTurns((prev) => prev.filter((item) => item.key !== key));
  };

  const toggleTurnAgent = (turnKey: string, agentName: string): void => {
    setTurns((prev) =>
      prev.map((item) => {
        if (item.key !== turnKey) {
          return item;
        }
        const exists = item.agentNames.includes(agentName);
        return {
          ...item,
          agentNames: exists
            ? item.agentNames.filter((n) => n !== agentName)
            : [...item.agentNames, agentName],
        };
      }),
    );
  };

  const handleSubmit = async (
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> => {
    event.preventDefault();
    const trimmedTitle = title.trim();
    if (trimmedTitle.length === 0 || submitting) {
      return;
    }

    const chosenProject = projects.find((p) => p.id === projectId);
    const turnInputs: CreateSessionTurnInput[] = turns
      .filter((t) => t.title.trim().length > 0)
      .map((t) => ({
        title: t.title.trim(),
        round: t.round,
        requires: t.requires.trim() || 'Workspace ready',
        output_spec: {
          requirement: t.requirement,
          expected_kind: t.requirement === 'None' ? null : t.expectedKind,
          description:
            t.requirement === 'None'
              ? t.outputDescription.trim() || 'No output expected'
              : t.outputDescription.trim(),
        },
        human_gate: t.humanGate,
        loop_label: t.loopLabel.trim().length > 0 ? t.loopLabel.trim() : null,
        agent_names: [...t.agentNames],
      }));

    const req: CreateSessionRequest = {
      project_id: chosenProject?.id ?? null,
      project_name: chosenProject?.name ?? 'Workspace',
      title: trimmedTitle,
      brief: brief.trim() || trimmedTitle,
      yolo_enabled: yoloEnabled,
      turns: turnInputs,
    };

    setSubmitting(true);
    try {
      const created = await useSessionStore
        .getState()
        .createSession(req, spec003Client);
      onCreated(created);
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      data-testid="new-session-modal"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 p-4"
    >
      <div className="flex max-h-[90vh] w-full max-w-3xl flex-col rounded-xl border border-zinc-800 bg-[#121215] shadow-2xl">
        <div className="flex items-center justify-between border-b border-zinc-800 px-5 py-3.5">
          <div>
            <h2 className="text-sm font-semibold text-zinc-100">
              Start a personalized session
            </h2>
            <p className="mt-0.5 text-xs text-zinc-500">
              Configure your session brief and personalize each turn — turns can require an output, emit one optionally, or emit none.
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close new session modal"
            className="rounded-md p-1 text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form
          onSubmit={(event) => {
            void handleSubmit(event);
          }}
          className="flex-1 space-y-4 overflow-y-auto px-5 py-4"
        >
          <div className="grid grid-cols-3 gap-3">
            <label className="block">
              <span className="text-xs font-medium text-zinc-300">Project</span>
              <select
                data-testid="new-session-project"
                value={projectId}
                onChange={(e) => {
                  setProjectId(e.target.value);
                }}
                className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 focus:border-zinc-600 focus:outline-none"
              >
                {projects.length === 0 ? (
                  <option value="">Workspace</option>
                ) : (
                  projects.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))
                )}
              </select>
            </label>

            <label className="col-span-2 block">
              <span className="text-xs font-medium text-zinc-300">
                Session title
              </span>
              <input
                type="text"
                required
                data-testid="new-session-title"
                value={title}
                onChange={(e) => {
                  setTitle(e.target.value);
                }}
                placeholder="e.g. Build interactive 3D asset inspector"
                className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
              />
            </label>
          </div>

          <label className="block">
            <span className="text-xs font-medium text-zinc-300">
              Spec / Brief
            </span>
            <textarea
              rows={2}
              data-testid="new-session-brief"
              value={brief}
              onChange={(e) => {
                setBrief(e.target.value);
              }}
              placeholder="What should this session accomplish?"
              className="mt-1 w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
            />
          </label>

          <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-zinc-800/80 bg-[#0b0b0d] px-3 py-2.5">
            <div className="flex items-center gap-2">
              <span className="text-xs font-medium text-zinc-400">
                Turn preset:
              </span>
              {(
                [
                  { id: 'software-team', label: 'Software TeamTurns' },
                  {
                    id: 'discovery-optional',
                    label: 'Discovery & Build (Optional Outputs)',
                  },
                  { id: 'custom', label: 'Custom From Scratch' },
                ] as const
              ).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  data-testid={`new-session-preset-${item.id}`}
                  onClick={() => {
                    handleSelectPreset(item.id);
                  }}
                  className={
                    preset === item.id
                      ? 'rounded-md border border-zinc-600 bg-zinc-800 px-2.5 py-1 text-[11px] font-medium text-zinc-100'
                      : 'rounded-md border border-zinc-800 bg-[#121215] px-2.5 py-1 text-[11px] text-zinc-400 hover:text-zinc-200'
                  }
                >
                  {item.label}
                </button>
              ))}
            </div>

            <button
              type="button"
              data-testid="new-session-yolo"
              onClick={() => {
                setYoloEnabled((prev) => !prev);
              }}
              className={
                yoloEnabled
                  ? 'inline-flex items-center gap-1.5 rounded-md border border-amber-500/40 bg-amber-500/10 px-2.5 py-1 text-[11px] font-medium text-amber-300'
                  : 'inline-flex items-center gap-1.5 rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1 text-[11px] text-zinc-400 hover:text-zinc-200'
              }
            >
              <Zap className="h-3 w-3" />
              {yoloEnabled ? 'YOLO on' : 'YOLO off'}
            </button>
          </div>

          <div className="space-y-2.5">
            <div className="flex items-center justify-between">
              <span className="text-xs font-medium text-zinc-300">
                Personalized turns ({String(turns.length)})
              </span>
              <button
                type="button"
                data-testid="new-session-add-turn"
                onClick={addDraftTurn}
                className="inline-flex items-center gap-1 rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1 text-[11px] font-medium text-zinc-200 hover:bg-zinc-800"
              >
                <Plus className="h-3 w-3" />
                Add personalized turn
              </button>
            </div>

            <div className="space-y-2">
              {turns.map((turn, idx) => (
                <div
                  key={turn.key}
                  data-testid={`new-session-turn-draft-${String(idx)}`}
                  className="rounded-lg border border-zinc-800 bg-[#0b0b0d] p-3"
                >
                  <div className="grid grid-cols-12 items-center gap-2">
                    <input
                      type="text"
                      value={turn.title}
                      onChange={(e) => {
                        updateDraft(turn.key, { title: e.target.value });
                      }}
                      placeholder="Turn title"
                      className="col-span-4 rounded border border-zinc-800 bg-[#121215] px-2.5 py-1.5 text-xs text-zinc-100 focus:border-zinc-600 focus:outline-none"
                    />
                    <select
                      value={turn.requirement}
                      aria-label={`Output requirement for ${turn.title}`}
                      onChange={(e) => {
                        const found = ALL_TURN_OUTPUT_REQUIREMENTS.find(
                          (r) => r === e.target.value,
                        );
                        if (found !== undefined) {
                          updateDraft(turn.key, { requirement: found });
                        }
                      }}
                      className="col-span-3 rounded border border-zinc-800 bg-[#121215] px-2 py-1.5 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
                    >
                      {ALL_TURN_OUTPUT_REQUIREMENTS.map((req) => (
                        <option key={req} value={req}>
                          Output: {req}
                        </option>
                      ))}
                    </select>
                    {turn.requirement !== 'None' ? (
                      <select
                        value={turn.expectedKind}
                        aria-label={`Output kind for ${turn.title}`}
                        onChange={(e) => {
                          const found = ALL_OUTPUT_KINDS.find(
                            (k) => k === e.target.value,
                          );
                          if (found !== undefined) {
                            updateDraft(turn.key, { expectedKind: found });
                          }
                        }}
                        className="col-span-2 rounded border border-zinc-800 bg-[#121215] px-2 py-1.5 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
                      >
                        {ALL_OUTPUT_KINDS.map((kind) => (
                          <option key={kind} value={kind}>
                            {kind}
                          </option>
                        ))}
                      </select>
                    ) : (
                      <span className="col-span-2 text-[11px] text-zinc-500">
                        No output
                      </span>
                    )}
                    <label className="col-span-2 flex items-center gap-1.5 text-[11px] text-zinc-400">
                      <input
                        type="checkbox"
                        checked={turn.humanGate}
                        onChange={(e) => {
                          updateDraft(turn.key, {
                            humanGate: e.target.checked,
                          });
                        }}
                        className="h-3 w-3 accent-emerald-500"
                      />
                      Human gate
                    </label>
                    <div className="col-span-1 flex justify-end">
                      <button
                        type="button"
                        onClick={() => {
                          removeDraftTurn(turn.key);
                        }}
                        aria-label={`Remove ${turn.title}`}
                        className="rounded p-1 text-zinc-500 hover:bg-zinc-800 hover:text-rose-400"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>

                  <div className="mt-2 grid grid-cols-12 gap-2">
                    <input
                      type="text"
                      value={turn.requires}
                      onChange={(e) => {
                        updateDraft(turn.key, { requires: e.target.value });
                      }}
                      placeholder="Requires..."
                      className="col-span-4 rounded border border-zinc-800/80 bg-[#121215] px-2 py-1 text-[11px] text-zinc-300 placeholder:text-zinc-600 focus:outline-none"
                    />
                    <input
                      type="text"
                      value={turn.outputDescription}
                      onChange={(e) => {
                        updateDraft(turn.key, {
                          outputDescription: e.target.value,
                        });
                      }}
                      placeholder="Output expectation note..."
                      className="col-span-5 rounded border border-zinc-800/80 bg-[#121215] px-2 py-1 text-[11px] text-zinc-300 placeholder:text-zinc-600 focus:outline-none"
                    />
                    <input
                      type="text"
                      value={turn.loopLabel}
                      onChange={(e) => {
                        updateDraft(turn.key, { loopLabel: e.target.value });
                      }}
                      placeholder="Loop label (opt.)"
                      className="col-span-3 rounded border border-zinc-800/80 bg-[#121215] px-2 py-1 text-[11px] text-zinc-300 placeholder:text-zinc-600 focus:outline-none"
                    />
                  </div>

                  {agents.length > 0 ? (
                    <div className="mt-2 flex flex-wrap gap-1">
                      {agents.slice(0, 8).map((agent) => {
                        const selected = turn.agentNames.includes(agent.name);
                        return (
                          <button
                            key={agent.id}
                            type="button"
                            onClick={() => {
                              toggleTurnAgent(turn.key, agent.name);
                            }}
                            className={
                              selected
                                ? 'rounded border border-emerald-500/50 bg-emerald-500/10 px-2 py-0.5 text-[10px] text-emerald-200'
                                : 'rounded border border-zinc-800 bg-[#121215] px-2 py-0.5 text-[10px] text-zinc-500 hover:text-zinc-300'
                            }
                          >
                            {agent.name}
                          </button>
                        );
                      })}
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          </div>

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
              data-testid="new-session-submit"
              disabled={submitting || title.trim().length === 0}
              className="rounded-lg bg-zinc-100 px-4 py-1.5 text-xs font-semibold text-zinc-950 transition-opacity hover:bg-white disabled:opacity-40"
            >
              Start session
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

export function NewSessionModal(
  props: NewSessionModalProps,
): ReactElement | null {
  const { isOpen, ...rest } = props;
  if (!isOpen) {
    return null;
  }
  const instanceKey = rest.defaultProjectId ?? rest.projects[0]?.id ?? 'default';
  return <NewSessionModalBody key={instanceKey} {...rest} />;
}
