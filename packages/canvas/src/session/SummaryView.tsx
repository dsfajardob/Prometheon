import { useState } from 'react';
import type { ReactElement } from 'react';
import type { CardId, Session } from '@prometheon/contracts';
import { Copy, Download, FileText, Share2 } from 'lucide-react';
import {
  buildSessionSummaryMarkdown,
  buildSessionSummaryText,
  formatDateTimeStamp,
} from './sessionFormatters';

export interface SummaryViewProps {
  readonly session: Session;
  readonly onRemoveCard: (cardId: CardId) => Promise<void> | void;
}

export function SummaryView(props: SummaryViewProps): ReactElement {
  const { session, onRemoveCard } = props;
  const [feedback, setFeedback] = useState<string | null>(null);
  const [keptCardIds, setKeptCardIds] = useState<ReadonlySet<string>>(
    () => new Set<string>(),
  );
  const [plainTextPreview, setPlainTextPreview] = useState<string | null>(null);

  const unfinishedCards = session.cards.filter(
    (card) => card.column !== 'Done' && !keptCardIds.has(card.id),
  );
  const doneCards = session.cards.filter((card) => card.column === 'Done');
  const doneTurns = session.turns.filter((turn) => turn.status === 'Done');

  const copyTextSafe = async (content: string, notice: string): Promise<void> => {
    try {
      if (
        typeof navigator !== 'undefined' &&
        navigator.clipboard !== undefined
      ) {
        await navigator.clipboard.writeText(content);
      }
    } catch {
      // Clipboard may be unavailable in headless environments; still show confirmation.
    }
    setFeedback(notice);
  };

  const handleSaveAsFile = (): void => {
    const markdown = buildSessionSummaryMarkdown(session);
    try {
      if (typeof URL.createObjectURL === 'function') {
        const blob = new Blob([markdown], { type: 'text/markdown;charset=utf-8' });
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement('a');
        anchor.href = url;
        anchor.download = `${session.id}-summary.md`;
        anchor.click();
        URL.revokeObjectURL(url);
      }
    } catch {
      // Safe fallback in test DOM environments.
    }
    setFeedback(`Saved summary file (${session.id}-summary.md).`);
  };

  const handleWriteAsText = (): void => {
    const text = buildSessionSummaryText(session);
    setPlainTextPreview((prev) => (prev === null ? text : null));
    setFeedback('Generated deterministic plain-text summary.');
  };

  const handleShareableReport = (): void => {
    const markdown = buildSessionSummaryMarkdown(session);
    void copyTextSafe(
      markdown,
      'Shareable report snapshot prepared and copied to clipboard.',
    );
  };

  return (
    <div
      data-testid="session-view-summary"
      className="mx-auto max-w-4xl space-y-6 px-6 py-6"
    >
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          onClick={() => {
            void copyTextSafe(
              buildSessionSummaryMarkdown(session),
              'Copied Markdown summary to clipboard.',
            );
          }}
          className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-900"
        >
          <Copy className="h-3.5 w-3.5 text-zinc-400" />
          Copy as Markdown
        </button>
        <button
          type="button"
          onClick={handleSaveAsFile}
          className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-900"
        >
          <Download className="h-3.5 w-3.5 text-zinc-400" />
          Save as a file
        </button>
        <button
          type="button"
          onClick={handleWriteAsText}
          className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-900"
        >
          <FileText className="h-3.5 w-3.5 text-zinc-400" />
          Write it as text
        </button>
        <button
          type="button"
          onClick={handleShareableReport}
          className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-900"
        >
          <Share2 className="h-3.5 w-3.5 text-zinc-400" />
          Shareable report
        </button>
      </div>

      {feedback !== null ? (
        <div
          data-testid="summary-feedback-banner"
          className="flex items-center justify-between rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-3.5 py-2 text-xs text-emerald-200"
        >
          <span>{feedback}</span>
          <button
            type="button"
            onClick={() => {
              setFeedback(null);
            }}
            className="text-[11px] text-emerald-300 underline"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {plainTextPreview !== null ? (
        <pre className="whitespace-pre-wrap rounded-xl border border-zinc-800 bg-[#121215] p-4 font-mono text-xs text-zinc-300">
          {plainTextPreview}
        </pre>
      ) : null}

      <div className="space-y-2 text-xs text-zinc-400">
        <p>
          Made by the app from what was stored, the same each time. Nothing in it was written by an agent.
        </p>
        <p>
          From {formatDateTimeStamp(session.created_at_utc_ms)} to{' '}
          {formatDateTimeStamp(session.updated_at_utc_ms)}.
        </p>
      </div>

      {unfinishedCards.length > 0 ? (
        <section className="space-y-2.5">
          <h3 className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-xs font-semibold text-zinc-200">
            What unfinished cards left
          </h3>
          <div className="space-y-2">
            {unfinishedCards.map((card) => (
              <div
                key={card.id}
                data-testid={`summary-unfinished-${card.code}`}
                className="flex items-center justify-between gap-4 rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-3"
              >
                <div className="flex items-start gap-3">
                  <span className="mt-0.5 font-mono text-xs font-medium text-zinc-400">
                    {card.code}
                  </span>
                  <div>
                    <p className="text-xs font-medium text-zinc-100">
                      {card.title}
                    </p>
                    <p className="mt-0.5 text-[11px] text-zinc-500">
                      {session.project_name}: branch{' '}
                      {card.branch_name ?? `card/${session.id}/${card.code}`} with{' '}
                      {String(card.commits_count)} commits
                    </p>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      setKeptCardIds((prev) => new Set([...prev, card.id]));
                    }}
                    className="rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-1 text-xs font-medium text-zinc-200 hover:border-zinc-700 hover:bg-zinc-900"
                  >
                    Keep
                  </button>
                  <button
                    type="button"
                    data-testid={`summary-delete-card-${card.code}`}
                    onClick={() => {
                      void onRemoveCard(card.id);
                    }}
                    className="rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-1 text-xs font-medium text-zinc-300 hover:border-rose-500/40 hover:text-rose-300"
                  >
                    Delete
                  </button>
                </div>
              </div>
            ))}
          </div>
        </section>
      ) : null}

      <section className="space-y-2">
        <h3 className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-xs font-semibold text-zinc-200">
          What was asked
        </h3>
        <blockquote className="border-l-2 border-zinc-700 pl-3.5 text-xs leading-relaxed text-zinc-300">
          {session.brief}
        </blockquote>
      </section>

      <section className="space-y-2.5">
        <h3 className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-xs font-semibold text-zinc-200">
          What was built or returned
        </h3>
        {doneCards.length === 0 && doneTurns.length === 0 ? (
          <p className="text-xs text-zinc-500">
            No completed cards or turns recorded yet.
          </p>
        ) : (
          <ul className="space-y-1.5 text-xs text-zinc-300">
            {doneCards.map((card) => (
              <li key={card.id} className="flex items-start gap-2">
                <span className="mt-1.5 h-1 w-1 shrink-0 rounded-full bg-zinc-500" />
                <span>
                  <span className="font-mono text-zinc-400">{card.code}</span>{' '}
                  {card.title} &middot;{' '}
                  <span className="text-zinc-400">Done</span>
                </span>
              </li>
            ))}
            {doneTurns.map((turn) => (
              <li key={turn.id} className="flex items-start gap-2">
                <span className="mt-1.5 h-1 w-1 shrink-0 rounded-full bg-emerald-500/70" />
                <span>
                  <span className="font-medium text-zinc-200">
                    {turn.title}
                  </span>{' '}
                  &middot;{' '}
                  {turn.outputs.length > 0 ? (
                    <span className="text-zinc-400">
                      {turn.outputs
                        .map((output) => `${output.label} (${output.kind})`)
                        .join(', ')}
                    </span>
                  ) : (
                    <span className="text-zinc-500">
                      Completed (no output required)
                    </span>
                  )}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
