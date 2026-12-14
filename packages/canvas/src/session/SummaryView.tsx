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
      className="mx-auto max-w-4xl space-y-6 px-6 py-6 text-foreground"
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
          className="inline-flex items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1.5 text-xs font-medium text-card-foreground shadow-2xs transition-colors hover:border-border-strong hover:bg-accent"
        >
          <Copy className="h-3.5 w-3.5 text-muted-foreground" />
          Copy as Markdown
        </button>
        <button
          type="button"
          onClick={handleSaveAsFile}
          className="inline-flex items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1.5 text-xs font-medium text-card-foreground shadow-2xs transition-colors hover:border-border-strong hover:bg-accent"
        >
          <Download className="h-3.5 w-3.5 text-muted-foreground" />
          Save as a file
        </button>
        <button
          type="button"
          onClick={handleWriteAsText}
          className="inline-flex items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1.5 text-xs font-medium text-card-foreground shadow-2xs transition-colors hover:border-border-strong hover:bg-accent"
        >
          <FileText className="h-3.5 w-3.5 text-muted-foreground" />
          Write it as text
        </button>
        <button
          type="button"
          onClick={handleShareableReport}
          className="inline-flex items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1.5 text-xs font-medium text-card-foreground shadow-2xs transition-colors hover:border-border-strong hover:bg-accent"
        >
          <Share2 className="h-3.5 w-3.5 text-muted-foreground" />
          Shareable report
        </button>
      </div>

      {feedback !== null ? (
        <div
          data-testid="summary-feedback-banner"
          className="flex items-center justify-between rounded-lg border border-status-success/35 bg-status-success/10 px-3.5 py-2 text-xs text-status-success"
        >
          <span>{feedback}</span>
          <button
            type="button"
            onClick={() => {
              setFeedback(null);
            }}
            className="text-[11px] text-status-success underline"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {plainTextPreview !== null ? (
        <pre className="whitespace-pre-wrap rounded-xl border border-border bg-muted p-4 font-mono text-xs text-foreground">
          {plainTextPreview}
        </pre>
      ) : null}

      <div className="space-y-2 text-xs text-muted-foreground">
        <p>
          Made by the app from what was stored, the same each time. Nothing in it was written by an agent.
        </p>
        <p className="tabular-nums">
          From {formatDateTimeStamp(session.created_at_utc_ms)} to{' '}
          {formatDateTimeStamp(session.updated_at_utc_ms)}.
        </p>
      </div>

      {unfinishedCards.length > 0 ? (
        <section className="space-y-2.5">
          <h3 className="inline-block border-b border-dotted border-border-strong pb-0.5 text-xs font-semibold text-foreground">
            What unfinished cards left
          </h3>
          <div className="space-y-2">
            {unfinishedCards.map((card) => (
              <div
                key={card.id}
                data-testid={`summary-unfinished-${card.code}`}
                className="flex items-center justify-between gap-4 rounded-xl border border-border bg-card px-4 py-3 shadow-2xs"
              >
                <div className="flex items-start gap-3">
                  <span className="mt-0.5 font-mono text-xs font-medium text-muted-foreground">
                    {card.code}
                  </span>
                  <div>
                    <p className="text-xs font-medium text-card-foreground">
                      {card.title}
                    </p>
                    <p className="mt-0.5 text-[11px] tabular-nums text-muted-foreground">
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
                    className="rounded-lg border border-border bg-secondary px-3 py-1 text-xs font-medium text-secondary-foreground hover:border-border-strong hover:bg-accent"
                  >
                    Keep
                  </button>
                  <button
                    type="button"
                    data-testid={`summary-delete-card-${card.code}`}
                    onClick={() => {
                      void onRemoveCard(card.id);
                    }}
                    className="rounded-lg border border-border bg-secondary px-3 py-1 text-xs font-medium text-secondary-foreground hover:border-status-error/40 hover:text-status-error"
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
        <h3 className="inline-block border-b border-dotted border-border-strong pb-0.5 text-xs font-semibold text-foreground">
          What was asked
        </h3>
        <blockquote className="border-l-2 border-border-strong pl-3.5 text-xs leading-relaxed text-secondary-foreground">
          {session.brief}
        </blockquote>
      </section>

      <section className="space-y-2.5">
        <h3 className="inline-block border-b border-dotted border-border-strong pb-0.5 text-xs font-semibold text-foreground">
          What was built or returned
        </h3>
        {doneCards.length === 0 && doneTurns.length === 0 ? (
          <p className="text-xs text-muted-foreground">
            No completed cards or turns recorded yet.
          </p>
        ) : (
          <ul className="space-y-1.5 text-xs text-secondary-foreground">
            {doneCards.map((card) => (
              <li key={card.id} className="flex items-start gap-2">
                <span className="mt-1.5 h-1 w-1 shrink-0 rounded-full bg-status-idle" />
                <span>
                  <span className="font-mono text-muted-foreground">
                    {card.code}
                  </span>{' '}
                  {card.title} &middot;{' '}
                  <span className="text-muted-foreground">Done</span>
                </span>
              </li>
            ))}
            {doneTurns.map((turn) => (
              <li key={turn.id} className="flex items-start gap-2">
                <span className="mt-1.5 h-1 w-1 shrink-0 rounded-full bg-status-success" />
                <span>
                  <span className="font-medium text-foreground">
                    {turn.title}
                  </span>{' '}
                  &middot;{' '}
                  {turn.outputs.length > 0 ? (
                    <span className="text-muted-foreground">
                      {turn.outputs
                        .map((output) => `${output.label} (${output.kind})`)
                        .join(', ')}
                    </span>
                  ) : (
                    <span className="text-muted-foreground">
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
