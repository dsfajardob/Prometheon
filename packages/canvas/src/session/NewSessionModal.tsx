import { useEffect, useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  ALL_TURN_OUTPUT_REQUIREMENTS,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  CreateSessionRequest,
  CreateSessionTurnInput,
  FlowId,
  OutputKind,
  Project,
  ProjectId,
  Session,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  TurnOutputRequirement,
} from '@prometheon/contracts';
import {
  computeSessionTemplateHasCardsContract,
  defaultDefinitionRegistry,
  useSessionStore,
} from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { AlertTriangle, FileUp, Kanban, Plus, Trash2, X, Zap } from 'lucide-react';

export interface NewSessionModalProps {
  readonly isOpen: boolean;
  readonly projects: readonly Project[];
  readonly defaultProjectId?: ProjectId | null | undefined;
  readonly agents: readonly AgentProfile[];
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly onClose: () => void;
  readonly onCreated: (session: Session) => void;
}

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

const CUSTOM_PRESET_ID = 'custom';

function buildCustomBlankTurnDraft(): EditableTurnDraft {
  return {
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
  };
}

function enrichTemplateDocument(
  doc: SessionTemplateDocument,
  agents: readonly AgentProfile[],
): SessionTemplateDocument {
  const flows = [
    ...defaultDefinitionRegistry.listFlowTemplates(),
    ...defaultDefinitionRegistry.listCreatedFlows(),
  ];
  const hasCards =
    doc.has_cards_contract ||
    computeSessionTemplateHasCardsContract(doc.config, agents, flows);
  return hasCards === doc.has_cards_contract
    ? doc
    : { ...doc, has_cards_contract: hasCards };
}

function mapTemplateConfigToTurnDrafts(
  config: SessionTemplateConfigFile,
  agents: readonly AgentProfile[],
): readonly EditableTurnDraft[] {
  const agentById = new Map<string, AgentProfile>();
  for (const agent of defaultDefinitionRegistry.listAgents()) {
    agentById.set(agent.id, agent);
  }
  for (const agent of agents) {
    agentById.set(agent.id, agent);
  }

  const sortedTurns = [...config.turns].sort(
    (a, b) => a.order_index - b.order_index,
  );

  return sortedTurns.map((turn, idx) => {
    const resolvedAgentNames: string[] = [];
    for (const agentId of turn.agent_ids ?? []) {
      const profile = agentById.get(agentId);
      const name = profile !== undefined ? profile.name : agentId;
      if (!resolvedAgentNames.includes(name)) {
        resolvedAgentNames.push(name);
      }
    }
    return {
      key: `${turn.id}-${String(idx)}`,
      title: turn.title,
      round: turn.round,
      requires: turn.requires,
      requirement: turn.output_spec.requirement,
      expectedKind: turn.output_spec.expected_kind ?? 'Text',
      outputDescription: turn.output_spec.description,
      humanGate: turn.human_gate,
      loopLabel: turn.loop_label ?? '',
      agentNames: resolvedAgentNames,
    };
  });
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

  const initialTemplates = useMemo<readonly SessionTemplateDocument[]>(
    () =>
      defaultDefinitionRegistry
        .listSessionTemplates()
        .map((doc) => enrichTemplateDocument(doc, agents)),
    [agents],
  );

  const [templates, setTemplates] =
    useState<readonly SessionTemplateDocument[]>(initialTemplates);
  const firstTemplate = templates[0];

  const [projectId, setProjectId] = useState<string>(
    defaultProjectId ?? projects[0]?.id ?? '',
  );
  const [title, setTitle] = useState<string>('');
  const [brief, setBrief] = useState<string>('');
  const [selectedTemplateId, setSelectedTemplateId] = useState<string>(
    firstTemplate !== undefined ? firstTemplate.template_id : CUSTOM_PRESET_ID,
  );
  const [selectedFlowId, setSelectedFlowId] = useState<FlowId | null>(
    firstTemplate !== undefined ? (firstTemplate.config.flow_id ?? null) : null,
  );
  const [yoloEnabled, setYoloEnabled] = useState<boolean>(
    firstTemplate !== undefined ? firstTemplate.config.yolo_default : false,
  );
  const [turns, setTurns] = useState<readonly EditableTurnDraft[]>(() =>
    firstTemplate !== undefined
      ? mapTemplateConfigToTurnDrafts(firstTemplate.config, agents)
      : [buildCustomBlankTurnDraft()],
  );
  const [showImportTemplate, setShowImportTemplate] = useState<boolean>(false);
  const [importTemplateJson, setImportTemplateJson] = useState<string>('');
  const [importTemplateError, setImportTemplateError] = useState<string | null>(
    null,
  );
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

  useEffect(() => {
    if (
      spec003Client === undefined ||
      typeof spec003Client.listSessionTemplates !== 'function'
    ) {
      return undefined;
    }
    let cancelled = false;
    void spec003Client
      .listSessionTemplates()
      .then((fetched) => {
        if (cancelled || !Array.isArray(fetched) || fetched.length === 0) {
          return;
        }
        setTemplates((prev) => {
          const byId = new Map<string, SessionTemplateDocument>();
          for (const existing of prev) {
            byId.set(existing.template_id, existing);
          }
          for (const doc of fetched) {
            byId.set(doc.template_id, enrichTemplateDocument(doc, agents));
          }
          return Array.from(byId.values());
        });
      })
      .catch(() => {
        // Offline or mocked client: fall back seamlessly to registered declarative templates.
      });
    return () => {
      cancelled = true;
    };
  }, [spec003Client, agents]);

  const handleSelectTemplate = (doc: SessionTemplateDocument): void => {
    setSelectedTemplateId(doc.template_id);
    setSelectedFlowId(doc.config.flow_id ?? null);
    setYoloEnabled(doc.config.yolo_default);
    setTurns(mapTemplateConfigToTurnDrafts(doc.config, agents));
  };

  const handleSelectCustom = (): void => {
    setSelectedTemplateId(CUSTOM_PRESET_ID);
    setSelectedFlowId(null);
    setYoloEnabled(false);
    setTurns([buildCustomBlankTurnDraft()]);
  };

  const handleImportTemplate = (): void => {
    const result =
      defaultDefinitionRegistry.registerSessionTemplateJson(importTemplateJson);
    if (!result.ok) {
      setImportTemplateError(result.errors.join(' '));
      return;
    }
    setImportTemplateError(null);
    const enriched = enrichTemplateDocument(result.document, agents);
    setTemplates((prev) => {
      const filtered = prev.filter(
        (item) => item.template_id !== enriched.template_id,
      );
      return [...filtered, enriched];
    });
    handleSelectTemplate(enriched);
    setImportTemplateJson('');
    setShowImportTemplate(false);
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
      flow_id: selectedFlowId,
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
        aria-labelledby="new-session-modal-title"
        data-testid="new-session-modal"
        className="flex max-h-[90vh] w-full max-w-3xl flex-col rounded-xl border border-border bg-popover text-popover-foreground shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-border px-5 py-3.5">
          <div>
            <h2
              id="new-session-modal-title"
              className="text-sm font-semibold text-popover-foreground"
            >
              Start a personalized session
            </h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              Configure your session brief and personalize each turn — turns can require an output, emit one optionally, or emit none.
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            disabled={submitting}
            aria-label="Close new session modal"
            className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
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
              <span className="text-xs font-medium text-foreground">
                Project
              </span>
              <select
                data-testid="new-session-project"
                value={projectId}
                onChange={(e) => {
                  setProjectId(e.target.value);
                }}
                className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs text-card-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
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
              <span className="text-xs font-medium text-foreground">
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
                className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
            </label>
          </div>

          <label className="block">
            <span className="text-xs font-medium text-foreground">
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
              className="mt-1 w-full rounded-lg border border-input bg-card px-3 py-2 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
            />
          </label>

          <div className="space-y-2.5 rounded-lg border border-border bg-muted/60 px-3 py-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-xs font-medium text-muted-foreground">
                  Session template:
                </span>
                {templates.map((doc) => {
                  const active = selectedTemplateId === doc.template_id;
                  return (
                    <button
                      key={doc.template_id}
                      type="button"
                      data-testid={`new-session-template-${doc.template_id}`}
                      onClick={() => {
                        handleSelectTemplate(doc);
                      }}
                      className={
                        active
                          ? 'inline-flex items-center gap-1.5 rounded-md border border-primary/50 bg-secondary px-2.5 py-1 text-[11px] font-medium text-foreground shadow-2xs'
                          : 'inline-flex items-center gap-1.5 rounded-md border border-border bg-card px-2.5 py-1 text-[11px] text-muted-foreground hover:border-border-strong hover:text-foreground'
                      }
                    >
                      <span>{doc.config.name}</span>
                      {doc.has_cards_contract ? (
                        <span
                          data-testid={`new-session-template-kanban-${doc.template_id}`}
                          className="inline-flex items-center gap-1 rounded border border-status-running/40 bg-status-running/12 px-1.5 py-0.5 text-[10px] font-medium text-status-running"
                        >
                          <Kanban className="h-2.5 w-2.5" />
                          Kanban Board
                        </span>
                      ) : null}
                    </button>
                  );
                })}
                <button
                  type="button"
                  data-testid="new-session-preset-custom"
                  onClick={handleSelectCustom}
                  className={
                    selectedTemplateId === CUSTOM_PRESET_ID
                      ? 'rounded-md border border-primary/50 bg-secondary px-2.5 py-1 text-[11px] font-medium text-foreground shadow-2xs'
                      : 'rounded-md border border-border bg-card px-2.5 py-1 text-[11px] text-muted-foreground hover:border-border-strong hover:text-foreground'
                  }
                >
                  Custom From Scratch
                </button>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  data-testid="new-session-import-template-toggle"
                  onClick={() => {
                    setShowImportTemplate((prev) => !prev);
                    setImportTemplateError(null);
                  }}
                  className="inline-flex items-center gap-1 rounded-md border border-border bg-card px-2.5 py-1 text-[11px] text-secondary-foreground hover:border-border-strong hover:text-foreground"
                >
                  <FileUp className="h-3 w-3" />
                  Import Session Template JSON
                </button>

                <button
                  type="button"
                  data-testid="new-session-yolo"
                  onClick={() => {
                    setYoloEnabled((prev) => !prev);
                  }}
                  className={
                    yoloEnabled
                      ? 'inline-flex items-center gap-1.5 rounded-md border border-status-warning/40 bg-status-warning/12 px-2.5 py-1 text-[11px] font-medium text-status-warning'
                      : 'inline-flex items-center gap-1.5 rounded-md border border-border bg-card px-2.5 py-1 text-[11px] text-muted-foreground hover:border-border-strong hover:text-foreground'
                  }
                >
                  <Zap className="h-3 w-3" />
                  {yoloEnabled ? 'YOLO on' : 'YOLO off'}
                </button>
              </div>
            </div>

            {showImportTemplate ? (
              <div className="space-y-2 rounded-lg border border-border bg-card p-2.5">
                <textarea
                  rows={4}
                  data-testid="new-session-import-template-input"
                  value={importTemplateJson}
                  onChange={(e) => {
                    setImportTemplateJson(e.target.value);
                  }}
                  placeholder='Paste SessionTemplateConfigFile JSON ({"schema_version":1,"template_id":"tpl_custom","name":"...",...})'
                  className="w-full rounded border border-input bg-muted px-2.5 py-1.5 font-mono text-[11px] text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
                />
                {importTemplateError !== null ? (
                  <div
                    data-testid="new-session-import-template-error"
                    className="flex items-center gap-2 rounded border border-status-error/40 bg-status-error/10 px-2.5 py-1.5 text-[11px] text-status-error"
                  >
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-status-error" />
                    <span>{importTemplateError}</span>
                  </div>
                ) : null}
                <div className="flex justify-end">
                  <button
                    type="button"
                    data-testid="new-session-import-template-submit"
                    onClick={handleImportTemplate}
                    className="rounded-md bg-primary-solid px-3 py-1 text-[11px] font-semibold text-primary-solid-foreground hover:opacity-90"
                  >
                    Import template
                  </button>
                </div>
              </div>
            ) : null}
          </div>

          <div className="space-y-2.5">
            <div className="flex items-center justify-between">
              <span className="text-xs font-medium tabular-nums text-foreground">
                Personalized turns ({String(turns.length)})
              </span>
              <button
                type="button"
                data-testid="new-session-add-turn"
                onClick={addDraftTurn}
                className="inline-flex items-center gap-1 rounded-md border border-border bg-secondary px-2.5 py-1 text-[11px] font-medium text-secondary-foreground hover:bg-accent hover:text-accent-foreground"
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
                  className="rounded-lg border border-border bg-muted/40 p-3"
                >
                  <div className="grid grid-cols-12 items-center gap-2">
                    <input
                      type="text"
                      value={turn.title}
                      onChange={(e) => {
                        updateDraft(turn.key, { title: e.target.value });
                      }}
                      placeholder="Turn title"
                      className="col-span-4 rounded border border-input bg-card px-2.5 py-1.5 text-xs text-card-foreground focus:border-ring focus:outline-none"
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
                      className="col-span-3 rounded border border-input bg-card px-2 py-1.5 text-xs text-card-foreground focus:border-ring focus:outline-none"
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
                        className="col-span-2 rounded border border-input bg-card px-2 py-1.5 text-xs text-card-foreground focus:border-ring focus:outline-none"
                      >
                        {ALL_OUTPUT_KINDS.map((kind) => (
                          <option key={kind} value={kind}>
                            {kind}
                          </option>
                        ))}
                      </select>
                    ) : (
                      <span className="col-span-2 text-[11px] text-muted-foreground">
                        No output
                      </span>
                    )}
                    <label className="col-span-2 flex items-center gap-1.5 text-[11px] text-muted-foreground">
                      <input
                        type="checkbox"
                        checked={turn.humanGate}
                        onChange={(e) => {
                          updateDraft(turn.key, {
                            humanGate: e.target.checked,
                          });
                        }}
                        className="h-3 w-3 accent-primary"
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
                        className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-status-error"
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
                      className="col-span-4 rounded border border-input bg-card px-2 py-1 text-[11px] text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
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
                      className="col-span-5 rounded border border-input bg-card px-2 py-1 text-[11px] text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
                    />
                    <input
                      type="text"
                      value={turn.loopLabel}
                      onChange={(e) => {
                        updateDraft(turn.key, { loopLabel: e.target.value });
                      }}
                      placeholder="Loop label (opt.)"
                      className="col-span-3 rounded border border-input bg-card px-2 py-1 text-[11px] text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
                    />
                  </div>

                  {agents.length > 0 ? (
                    <div className="mt-2 flex flex-wrap gap-1">
                      {agents.map((agent) => {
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
                                ? 'rounded border border-status-success/50 bg-status-success/12 px-2 py-0.5 text-[10px] font-medium text-status-success'
                                : 'rounded border border-border bg-card px-2 py-0.5 text-[10px] text-muted-foreground hover:border-border-strong hover:text-foreground'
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
              data-testid="new-session-submit"
              disabled={submitting || title.trim().length === 0}
              className="rounded-lg bg-primary-solid px-4 py-1.5 text-xs font-semibold text-primary-solid-foreground transition-opacity hover:opacity-90 disabled:opacity-40"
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
