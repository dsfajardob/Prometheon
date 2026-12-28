import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { CopySpecToProjectResponse, LinkedFolder, ProjectSpecSummary, SessionId, SessionStatus, SpecCardColumnCounts, SpecProgressReport } from '@prometheon/contracts';
import { Badge, Button, ErrorBanner, Icon, NativeSelect, part, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey, NativeSelectOption } from '@prometheon/ui';
import { formatUtcTimestamp } from './shared';
import { formatSessionStatusLabel } from '../session/sessionFormatters';

export interface SpecProgressPanelProps {
  readonly spec: ProjectSpecSummary;
  readonly report: SpecProgressReport | null;
  readonly linkedFolders: readonly LinkedFolder[];
  readonly selectedVersion: number;
  readonly loading?: boolean | undefined;
  readonly copying?: boolean | undefined;
  readonly markingDone?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly copyResult?: CopySpecToProjectResponse | null | undefined;
  readonly onRefresh: () => void;
  readonly onOpenSession: (sessionId: SessionId) => void;
  readonly onMarkDone: () => void;
  readonly onCopyToProject: (folderId?: string) => void;
}

const CARD_COLS: readonly { readonly key: keyof SpecCardColumnCounts; readonly label: MessageKey }[] = [
  { key: 'backlog', label: 'board.column.backlog' }, { key: 'in_progress', label: 'specProgress.inProgress' }, { key: 'to_test', label: 'specProgress.toTest' },
  { key: 'human_review', label: 'specProgress.humanReview' }, { key: 'done', label: 'session.done' }, { key: 'blocked', label: 'board.column.blocked' },
];
const SESSION_TONE: Readonly<Record<SessionStatus, BadgeTone>> = { Completed: 'success', NeedsYou: 'warning', BlockedNeedsYou: 'warning', Failed: 'danger', Running: 'info', Paused: 'neutral', Stopped: 'neutral', StoppedAtLimit: 'warning', Pausing: 'neutral', BetweenRounds: 'neutral', Cancelled: 'neutral' };

export function SpecProgressPanel(props: SpecProgressPanelProps): ReactElement {
  const { spec, report, linkedFolders, selectedVersion, loading = false, copying = false, markingDone = false, errorMessage, copyResult, onRefresh, onOpenSession, onMarkDone, onCopyToProject } = props;
  const { t } = useI18n();
  const writable = useMemo(() => linkedFolders.filter((f) => f.access === 'ReadWrite'), [linkedFolders]);
  const defaultId = writable.find((f) => f.is_primary_output)?.id ?? writable[0]?.id ?? '';
  const [chosenId, setChosenId] = useState<string>('');
  const folderId = writable.some((f) => f.id === chosenId) ? chosenId : defaultId;
  const folderOpts = useMemo<readonly NativeSelectOption[]>(() => writable.map((f) => ({ value: f.id, label: `${f.label} (${f.path})` })), [writable]);

  return (
    <div data-testid="spec-progress-panel" className="space-y-4">
      {report?.suggest_done ? (
        <div role="status" data-testid="spec-suggest-done-banner" className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-status-success/30 bg-status-success/10 px-3 py-2.5 text-xs text-foreground">
          <div className="flex items-center gap-2"><Icon name="check-circle-2" className="h-4 w-4 shrink-0 text-status-success" aria-hidden="true" /><span className="font-medium">{t('specProgress.allDone')}</span></div>
          <Button type="button" variant="secondary" size="xs" disabled={markingDone || spec.status === 'Done'} testId="spec-mark-done-button" onClick={onMarkDone}>
            <span>{spec.status === 'Done' ? t('specProgress.marked') : markingDone ? t('specProgress.updating') : t('specProgress.markDone')}</span>
          </Button>
        </div>
      ) : null}
      {errorMessage != null && errorMessage.trim().length > 0 ? <ErrorBanner title={t('specProgress.error')} messages={[errorMessage]} testId="spec-progress-error" /> : null}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="text-xs font-medium text-foreground tabular-nums" data-testid="spec-progress-summary">
          {report !== null ? t('specProgress.summary', { sessions: report.linked_sessions.length, done: report.done_cards, total: report.total_cards }) : t('specProgress.notLoaded')}
        </div>
        <Button type="button" variant="ghost" size="xs" disabled={loading} testId="spec-progress-refresh-button" onClick={onRefresh}>
          <Icon name="refresh-cw" className={`h-3 w-3 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" /><span>{loading ? t('specProgress.refreshing') : t('preflight.refresh')}</span>
        </Button>
      </div>
      {report !== null ? (
        <>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-6" data-testid="spec-progress-columns">
            {CARD_COLS.map((c) => (
              <div key={c.key} {...part('stat')} data-testid={`spec-progress-col-${c.key}`} className="rounded-md border border-border bg-muted/40 px-2.5 py-2">
                <div className="text-2xs text-muted-foreground">{t(c.label)}</div>
                <div className="mt-0.5 text-sm font-semibold tabular-nums text-foreground">{String(report.card_counts[c.key])}</div>
              </div>
            ))}
          </div>
          <div className="space-y-1.5">
            <h4 className="text-xs font-semibold text-foreground">{t('specProgress.linked')}</h4>
            {report.linked_sessions.length === 0 ? <p data-testid="spec-linked-sessions-empty" className="text-xs text-muted-foreground">{t('specProgress.noLinked')}</p> : (
              <ul {...part('card')} className="divide-y divide-border rounded-md border border-border bg-card" data-testid="spec-linked-sessions-list">
                {report.linked_sessions.map((ses) => (
                  <li key={ses.session_id} data-testid={`spec-linked-session-${ses.session_id}`} className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                    <div className="flex min-w-0 items-center gap-2">
                      <button type="button" {...part('link')} data-testid={`spec-linked-session-open-${ses.session_id}`} onClick={(): void => { onOpenSession(ses.session_id); }} className="inline-flex cursor-pointer items-center gap-1 truncate font-medium text-foreground transition-colors hover:text-primary"><span className="truncate">{ses.title}</span><Icon name="external-link" className="h-3 w-3 shrink-0" aria-hidden="true" /></button>
                      <Badge tone={SESSION_TONE[ses.status]}>{formatSessionStatusLabel(ses.status)}</Badge>
                      {ses.spec_version != null ? <span className="tabular-nums text-2xs text-muted-foreground">{`v${String(ses.spec_version)}`}</span> : null}
                    </div>
                    <div className="flex items-center gap-2.5 text-2xs tabular-nums text-muted-foreground"><span>{t('specProgress.cards', { done: ses.done_cards, total: ses.total_cards })}</span><span>{formatUtcTimestamp(ses.updated_at_utc_ms)}</span></div>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </>
      ) : null}
      <div {...part('well')} className="rounded-md border border-border bg-muted/30 p-3">
        <div className="flex flex-wrap items-end gap-3">
          <div className="min-w-48 flex-1"><NativeSelect id="spec-copy-folder-select" label={t('specProgress.targetFolder')} value={folderId} options={folderOpts} disabled={copying || writable.length === 0} testId="spec-copy-folder-select" onChange={setChosenId} /></div>
          <Button type="button" variant="secondary" size="sm" disabled={copying || writable.length === 0} testId="spec-progress-copy-button" onClick={(): void => { onCopyToProject(folderId.length > 0 ? folderId : undefined); }}>
            <Icon name="copy" className="h-3.5 w-3.5" aria-hidden="true" /><span>{copying ? t('specProgress.copying') : t('specProgress.copy', { version: selectedVersion })}</span>
          </Button>
        </div>
        {writable.length === 0 ? <p className="mt-1.5 text-2xs text-muted-foreground">{t('specProgress.noWritable')}</p> : null}
        {copyResult != null ? <p className="mt-1.5 font-mono text-2xs tabular-nums text-status-success">{t('specProgress.written', { path: copyResult.written_path, bytes: copyResult.bytes_written })}</p> : null}
      </div>
    </div>
  );
}
