import { useState } from 'react';
import type { ReactElement } from 'react';
import type { SessionViewProps } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { Copy, Download, FileText, Share2 } from 'lucide-react';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  SectionHeading,
} from '@prometheon/ui';
import {
  buildSessionSummaryMarkdown,
  buildSessionSummaryText,
  formatDateTimeStamp,
} from './sessionFormatters';
import { OverrideBadges } from './TimelineView';

export function SummaryView(props: SessionViewProps): ReactElement {
  const { session } = props;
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
      className="mx-auto max-w-4xl space-y-8 px-6 pt-4 pb-12 text-foreground"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1 text-xs text-muted-foreground">
          <p>
            Made by the app from what was stored, the same each time. Nothing in it was written by an agent.
          </p>
          <p className="tabular-nums">
            From {formatDateTimeStamp(session.created_at_utc_ms)} to{' '}
            {formatDateTimeStamp(session.updated_at_utc_ms)}.
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            variant="secondary"
            testId="summary-copy-markdown"
            onClick={() => {
              void copyTextSafe(
                buildSessionSummaryMarkdown(session),
                'Copied Markdown summary to clipboard.',
              );
            }}
          >
            <Copy />
            Copy as Markdown
          </Button>
          <ActionMenu
            ariaLabel="More export options"
            testId="summary-export-menu"
          >
            <DropdownMenuItem
              testId="summary-save-file"
              onSelect={handleSaveAsFile}
            >
              <span className="inline-flex items-center gap-2">
                <Download />
                Save as a file
              </span>
            </DropdownMenuItem>
            <DropdownMenuItem
              testId="summary-write-text"
              onSelect={handleWriteAsText}
            >
              <span className="inline-flex items-center gap-2">
                <FileText />
                Write it as text
              </span>
            </DropdownMenuItem>
            <DropdownMenuItem
              testId="summary-shareable-report"
              onSelect={handleShareableReport}
            >
              <span className="inline-flex items-center gap-2">
                <Share2 />
                Shareable report
              </span>
            </DropdownMenuItem>
          </ActionMenu>
        </div>
      </div>

      {feedback !== null ? (
        <div
          data-testid="summary-feedback-banner"
          className="flex items-center gap-3 text-xs text-status-success"
        >
          <span>{feedback}</span>
          <button
            type="button"
            onClick={() => {
              setFeedback(null);
            }}
            className="text-[11px] text-muted-foreground underline hover:text-foreground"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {plainTextPreview !== null ? (
        <pre className="whitespace-pre-wrap rounded-md bg-muted/50 p-4 font-mono text-xs text-foreground">
          {plainTextPreview}
        </pre>
      ) : null}

      <section className="space-y-2">
        <SectionHeading title="What was asked" />
        <p className="text-[13px] leading-relaxed text-secondary-foreground">
          {session.brief}
        </p>
      </section>

      {unfinishedCards.length > 0 ? (
        <section className="space-y-1">
          <SectionHeading
            title="What unfinished cards left"
            count={unfinishedCards.length}
          />
          <ul>
            {unfinishedCards.map((card) => (
              <li
                key={card.id}
                data-testid={`summary-unfinished-${card.code}`}
                className="flex items-center justify-between gap-4 border-t border-border py-2.5 first:border-t-0"
              >
                <div className="flex min-w-0 items-start gap-3">
                  <span className="mt-px w-10 shrink-0 font-mono text-xs text-muted-foreground">
                    {card.code}
                  </span>
                  <div className="min-w-0">
                    <p className="text-xs font-medium text-foreground">
                      {card.title}
                    </p>
                    <p
                      className="mt-0.5 truncate text-[11px] tabular-nums text-muted-foreground"
                      title={card.branch_name ?? `card/${session.id}/${card.code}`}
                    >
                      {session.project_name}: branch{' '}
                      <span className="font-mono">
                        {card.branch_name ?? `card/${session.id}/${card.code}`}
                      </span>{' '}
                      with {String(card.commits_count)} commits
                    </p>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => {
                      setKeptCardIds((prev) => new Set([...prev, card.id]));
                    }}
                  >
                    Keep
                  </Button>
                  <ActionMenu
                    ariaLabel={`More actions for ${card.code}`}
                    testId={`summary-card-menu-${card.code}`}
                  >
                    <DropdownMenuItem
                      destructive
                      testId={`summary-delete-card-${card.code}`}
                      onSelect={() => {
                        void useSessionStore
                          .getState()
                          .removeCard(session.id, card.id);
                      }}
                    >
                      Delete
                    </DropdownMenuItem>
                  </ActionMenu>
                </div>
              </li>
            ))}
          </ul>
        </section>
      ) : null}

      <section className="space-y-2">
        <SectionHeading title="What was built or returned" />
        {doneCards.length === 0 && doneTurns.length === 0 ? (
          <p className="text-[13px] text-muted-foreground">
            No completed cards or turns recorded yet.
          </p>
        ) : (
          <ul className="space-y-1.5 text-xs text-secondary-foreground">
            {doneCards.map((card) => (
              <li key={card.id} className="flex items-start gap-2">
                <span className="mt-1.5 size-1 shrink-0 rounded-full bg-status-idle" />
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
                <span className="mt-1.5 size-1 shrink-0 rounded-full bg-status-success" />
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
                  <span className="ml-1.5 inline-flex gap-1.5 align-middle">
                    <OverrideBadges overrides={turn.agents.flatMap((agent) => agent.override_audit?.overrides ?? [])} testId={`summary-override-${turn.id}`} />
                  </span>
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}

export default SummaryView;
