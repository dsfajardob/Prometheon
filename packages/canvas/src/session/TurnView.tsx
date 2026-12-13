import { useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { ALL_OUTPUT_KINDS } from '@prometheon/contracts';
import type {
  OutputKind,
  Session,
  SessionTurn,
  TurnId,
  TurnOutputRecord,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import { Check, Pencil, Play, RotateCcw, Send } from 'lucide-react';
import {
  formatDateTimeStamp,
  formatDurationCompact,
  formatRelativeTime,
  formatTokensCompact,
  formatTurnOutputExpectation,
  formatTurnStatusLabel,
} from './sessionFormatters';

export interface TurnViewProps {
  readonly session: Session;
  readonly turn: SessionTurn | null;
  readonly onEditTurn: (turn: SessionTurn) => void;
  readonly onUpdateTurn: (
    turnId: TurnId,
    req: UpdateSessionTurnRequest,
  ) => Promise<void> | void;
  readonly onCompleteTurn: (
    turnId: TurnId,
    optionalOutput?: TurnOutputRecord | null,
  ) => Promise<void> | void;
}

function getTurnBadgeText(turn: SessionTurn): string {
  const roundMatch = /^(R\d+)\b/i.exec(turn.title.trim());
  if (roundMatch !== null && roundMatch[1] !== undefined) {
    return roundMatch[1].toUpperCase();
  }
  const numMatch = /^(\d+)\b/.exec(turn.title.trim());
  if (numMatch !== null && numMatch[1] !== undefined) {
    return numMatch[1];
  }
  return String(turn.order_index + 1);
}

function getStatusPillClass(status: SessionTurn['status']): string {
  switch (status) {
    case 'Done':
      return 'text-emerald-400';
    case 'Running':
      return 'text-sky-400';
    case 'WaitingForYou':
      return 'text-amber-400';
    case 'Failed':
      return 'text-rose-400';
    case 'Pending':
    case 'Skipped':
      return 'text-zinc-400';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

export function TurnView(props: TurnViewProps): ReactElement {
  const { session, turn, onEditTurn, onUpdateTurn, onCompleteTurn } = props;
  const [outputLabel, setOutputLabel] = useState<string>('');
  const [outputSummary, setOutputSummary] = useState<string>('');
  const [outputKind, setOutputKind] = useState<OutputKind>(
    turn?.output_spec.expected_kind ?? 'Text',
  );
  const [messageText, setMessageText] = useState<string>('');
  const [renderClockMs] = useState<number>(() => Date.now());

  if (turn === null) {
    return (
      <div
        data-testid="session-view-turn"
        className="mx-auto max-w-4xl px-6 py-10 text-center text-xs text-zinc-500"
      >
        Select or add a personalized turn from the turn line above.
      </div>
    );
  }

  const isTerminal = turn.status === 'Done' || turn.status === 'Skipped';
  const canCompleteWithoutOutput =
    !isTerminal && turn.output_spec.requirement !== 'Required';
  const canCompleteWithOutput =
    !isTerminal && turn.output_spec.requirement !== 'None';

  const handleCompleteWithOutput = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const now = Date.now();
    const label =
      outputLabel.trim().length > 0
        ? outputLabel.trim()
        : `${turn.title} output`;
    const summary =
      outputSummary.trim().length > 0
        ? outputSummary.trim()
        : turn.output_spec.description || `Completed ${turn.title}`;
    const record: TurnOutputRecord = {
      id: `out_${String(now)}`,
      label,
      kind: outputKind,
      summary,
      card_code: null,
      branch_or_path: null,
      status_badge: 'Ready',
      asset_hash: null,
      created_at_utc_ms: now,
    };
    setOutputLabel('');
    setOutputSummary('');
    void onCompleteTurn(turn.id, record);
  };

  const handleSendMessage = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const trimmed = messageText.trim();
    if (trimmed.length === 0) {
      return;
    }
    setMessageText('');
    void onUpdateTurn(turn.id, {
      add_conversation: {
        id: `conv_${String(Date.now())}`,
        speaker: 'You',
        role: 'Operator',
        text: trimmed,
        timestamp_utc_ms: Date.now(),
      },
      add_activity: `Operator sent note in ${turn.title}`,
    });
  };

  return (
    <div
      data-testid="session-view-turn"
      className="mx-auto max-w-4xl space-y-6 px-6 py-6"
    >
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-3">
          <span className="flex h-7 w-7 items-center justify-center rounded-full border border-zinc-700 bg-zinc-900 text-xs font-semibold text-zinc-200">
            {getTurnBadgeText(turn)}
          </span>
          <h2 className="text-base font-semibold text-zinc-100">
            {turn.title}
          </h2>
          <span
            className={`inline-flex items-center gap-1.5 text-xs font-medium ${getStatusPillClass(turn.status)}`}
          >
            <span className="h-1.5 w-1.5 rounded-full bg-current" />
            {formatTurnStatusLabel(turn.status)}
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            data-testid="turn-edit-button"
            onClick={() => {
              onEditTurn(turn);
            }}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs font-medium text-zinc-200 hover:border-zinc-700 hover:bg-zinc-900"
          >
            <Pencil className="h-3 w-3 text-zinc-400" />
            Edit turn
          </button>

          {turn.status === 'Pending' ? (
            <button
              type="button"
              onClick={() => {
                void onUpdateTurn(turn.id, {
                  status: 'Running',
                  add_activity: `Started ${turn.title}`,
                });
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs font-medium text-zinc-200 hover:border-zinc-700 hover:bg-zinc-900"
            >
              <Play className="h-3 w-3 text-emerald-400" />
              Start turn
            </button>
          ) : null}

          {turn.status === 'WaitingForYou' ? (
            <button
              type="button"
              onClick={() => {
                void onCompleteTurn(turn.id, null);
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/15 px-3 py-1.5 text-xs font-medium text-emerald-200 hover:bg-emerald-500/25"
            >
              <Check className="h-3 w-3" />
              Approve &amp; Continue
            </button>
          ) : null}

          {turn.status === 'Failed' ? (
            <button
              type="button"
              onClick={() => {
                void onUpdateTurn(turn.id, {
                  status: 'Running',
                  add_activity: `Retried ${turn.title}`,
                });
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-xs font-medium text-amber-200 hover:bg-amber-500/20"
            >
              <RotateCcw className="h-3 w-3" />
              Retry
            </button>
          ) : null}

          {canCompleteWithoutOutput ? (
            <button
              type="button"
              data-testid="turn-complete-no-output"
              onClick={() => {
                void onCompleteTurn(turn.id, null);
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-800"
            >
              <Check className="h-3 w-3 text-emerald-400" />
              Complete (no output)
            </button>
          ) : null}
        </div>
      </div>

      {/* Metadata strip */}
      <div className="grid grid-cols-4 gap-4 border-b border-zinc-800/80 pb-4 text-xs">
        <div>
          <div className="border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-500">
            Round
          </div>
          <div className="mt-1.5 font-medium text-zinc-200">
            {String(turn.round)}
          </div>
        </div>
        <div>
          <div className="border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-500">
            Started
          </div>
          <div className="mt-1.5 font-medium text-zinc-200">
            {formatDateTimeStamp(turn.started_at_utc_ms)}
          </div>
        </div>
        <div>
          <div className="border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-500">
            Ended
          </div>
          <div className="mt-1.5 font-medium text-zinc-200">
            {formatDateTimeStamp(turn.ended_at_utc_ms)}
          </div>
        </div>
        <div>
          <div className="border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-500">
            Duration
          </div>
          <div className="mt-1.5 font-medium text-zinc-200">
            {turn.duration_ms > 0
              ? formatDurationCompact(turn.duration_ms)
              : '—'}
          </div>
        </div>
      </div>

      {/* Requires & Expected output */}
      <div className="grid grid-cols-2 gap-6">
        <div>
          <h3 className="border-b border-zinc-800 pb-2 text-xs font-medium text-zinc-400">
            Requires
          </h3>
          <p className="mt-3 flex items-center gap-2 text-xs text-zinc-200">
            <Check className="h-3.5 w-3.5 text-emerald-400" />
            <span>{turn.requires || 'Workspace ready'}</span>
          </p>
        </div>
        <div>
          <h3 className="border-b border-zinc-800 pb-2 text-xs font-medium text-zinc-400">
            Expected output
          </h3>
          <p className="mt-3 text-xs text-zinc-300">
            {formatTurnOutputExpectation(turn.output_spec)}
          </p>
        </div>
      </div>

      {/* Inline output completion form when active & output allowed */}
      {canCompleteWithOutput ? (
        <form
          onSubmit={handleCompleteWithOutput}
          className="rounded-xl border border-zinc-800/90 bg-[#121215] p-3.5"
        >
          <div className="mb-2 flex items-center justify-between">
            <span className="text-xs font-medium text-zinc-200">
              Record turn output &amp; complete
            </span>
            <span className="text-[11px] text-zinc-500">
              Requirement: {turn.output_spec.requirement}
            </span>
          </div>
          <div className="grid grid-cols-12 gap-2">
            <input
              type="text"
              data-testid="turn-output-label-input"
              value={outputLabel}
              onChange={(e) => {
                setOutputLabel(e.target.value);
              }}
              placeholder="Output label (e.g. Architecture notes)"
              className="col-span-4 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
            />
            <select
              value={outputKind}
              onChange={(e) => {
                const found = ALL_OUTPUT_KINDS.find(
                  (k) => k === e.target.value,
                );
                if (found !== undefined) {
                  setOutputKind(found);
                }
              }}
              className="col-span-2 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2 py-1.5 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
            >
              {ALL_OUTPUT_KINDS.map((kind) => (
                <option key={kind} value={kind}>
                  {kind}
                </option>
              ))}
            </select>
            <input
              type="text"
              data-testid="turn-output-summary-input"
              value={outputSummary}
              onChange={(e) => {
                setOutputSummary(e.target.value);
              }}
              placeholder="Summary of what was done..."
              className="col-span-4 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
            />
            <button
              type="submit"
              data-testid="turn-complete-with-output"
              className="col-span-2 rounded-lg bg-zinc-100 px-3 py-1.5 text-xs font-semibold text-zinc-950 hover:bg-white"
            >
              Complete with output
            </button>
          </div>
        </form>
      ) : null}

      {/* Outputs */}
      <section className="space-y-2.5">
        <h3 className="border-b border-zinc-800 pb-2 text-xs font-medium text-zinc-400">
          Outputs
        </h3>
        {turn.outputs.length === 0 ? (
          <p className="text-xs text-zinc-500">
            No output recorded for this turn.
          </p>
        ) : (
          <div className="space-y-2">
            {turn.outputs.map((output) => (
              <div
                key={output.id}
                className="flex items-center justify-between gap-4 rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-3"
              >
                <div className="flex items-center gap-3">
                  {output.card_code !== null && output.card_code !== undefined ? (
                    <span className="font-mono text-xs text-zinc-400">
                      {output.card_code}
                    </span>
                  ) : (
                    <span className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] font-medium text-zinc-400">
                      {output.kind}
                    </span>
                  )}
                  <div>
                    <div className="text-xs font-medium text-zinc-100">
                      {output.label}
                    </div>
                    <div className="mt-0.5 text-[11px] text-zinc-500">
                      {output.summary}
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-3">
                  {output.branch_or_path !== null &&
                  output.branch_or_path !== undefined ? (
                    <span className="font-mono text-[11px] text-zinc-500">
                      {output.branch_or_path}
                    </span>
                  ) : null}
                  {output.status_badge !== null &&
                  output.status_badge !== undefined ? (
                    <span className="rounded-md border border-zinc-700/80 bg-zinc-900 px-2 py-0.5 text-[11px] font-medium text-zinc-200">
                      {output.status_badge}
                    </span>
                  ) : null}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Agents */}
      <section className="space-y-2.5">
        <h3 className="border-b border-zinc-800 pb-2 text-xs font-medium text-zinc-400">
          Agents
        </h3>
        {turn.agents.length === 0 ? (
          <p className="text-xs text-zinc-400">
            {turn.human_gate
              ? 'No agent runs in this turn: waiting for you.'
              : 'No agent runs recorded for this turn.'}
          </p>
        ) : (
          <div className="space-y-2">
            {turn.agents.map((exec) => {
              const totalTok =
                exec.tokens.input_tokens + exec.tokens.output_tokens;
              return (
                <div
                  key={`${exec.agent_name}-${exec.model_label}`}
                  className="flex items-center justify-between rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-2.5 text-xs"
                >
                  <div className="flex items-center gap-3">
                    <span className="font-medium text-zinc-100">
                      {exec.agent_name}
                    </span>
                    <span className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-400">
                      {exec.model_label}
                    </span>
                    {exec.note !== null && exec.note !== undefined ? (
                      <span className="text-[11px] text-zinc-400">
                        {exec.note}
                      </span>
                    ) : null}
                  </div>
                  <div className="flex items-center gap-4 text-[11px] text-zinc-400">
                    <span>
                      {exec.duration_ms > 0
                        ? formatDurationCompact(exec.duration_ms)
                        : '—'}
                    </span>
                    <span>{formatTokensCompact(totalTok)} tok</span>
                    <span className={getStatusPillClass(exec.status)}>
                      {formatTurnStatusLabel(exec.status)}
                    </span>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* Conversation */}
      <section className="space-y-3">
        <h3 className="border-b border-zinc-800 pb-2 text-xs font-medium text-zinc-400">
          Conversation
        </h3>
        {turn.conversation.length === 0 ? (
          <p className="text-xs text-zinc-500">
            No question, answer or brief was exchanged.
          </p>
        ) : (
          <div className="space-y-2">
            {turn.conversation.map((item) => (
              <div
                key={item.id}
                className="rounded-lg border border-zinc-800/80 bg-[#121215] px-3.5 py-2.5 text-xs"
              >
                <div className="flex items-center justify-between text-[11px] text-zinc-500">
                  <span className="font-medium text-zinc-300">
                    {item.speaker} ({item.role})
                  </span>
                  <span>
                    {formatRelativeTime(
                      item.timestamp_utc_ms,
                      session.updated_at_utc_ms,
                    )}
                  </span>
                </div>
                <p className="mt-1 text-zinc-200">{item.text}</p>
              </div>
            ))}
          </div>
        )}

        <form onSubmit={handleSendMessage} className="flex gap-2">
          <input
            type="text"
            value={messageText}
            onChange={(e) => {
              setMessageText(e.target.value);
            }}
            placeholder="Post an answer or brief note to this turn..."
            className="flex-1 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
          />
          <button
            type="submit"
            disabled={messageText.trim().length === 0}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
          >
            <Send className="h-3 w-3" />
            Send
          </button>
        </form>
      </section>

      {/* Activity */}
      <section className="space-y-2.5">
        <h3 className="border-b border-zinc-800 pb-2 text-xs font-medium text-zinc-400">
          Activity
        </h3>
        {turn.activity.length === 0 ? (
          <p className="text-xs text-zinc-500">No activity logged yet.</p>
        ) : (
          <div className="space-y-1.5 font-mono text-[11px]">
            {turn.activity.map((entry) => (
              <div key={entry.id} className="flex items-baseline gap-4">
                <span className="w-20 shrink-0 text-zinc-500">
                  {formatRelativeTime(
                    entry.timestamp_utc_ms,
                    Math.max(renderClockMs, session.updated_at_utc_ms),
                  )}
                </span>
                <span className="text-zinc-300">{entry.text}</span>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
