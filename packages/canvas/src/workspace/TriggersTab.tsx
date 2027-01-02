import { useCallback, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  FlowGraph,
  Project,
  SessionId,
  TriggerConfig,
  TriggerDraft,
  TriggerDryRun,
  TriggerId,
  TriggerKind,
  TriggerRunOutcome,
  TriggerRunRecord,
} from '@prometheon/contracts';
import { canEnableTrigger, useDisclaimerStore, useProjectStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  DropdownMenuItem,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
  Icon,
  PageContainer,
  SectionHeading,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { TriggerEditorModal } from './TriggerEditorModal';

/** The trigger calls of the daemon client this tab uses. */
export type TriggersClient = Pick<
  Spec003ApiClient,
  'listProjectTriggers' | 'createTrigger' | 'updateTrigger' | 'deleteTrigger' | 'runTrigger' | 'dryRunTrigger' | 'listTriggerRuns'
>;

export interface TriggersTabProps {
  readonly project: Project;
  readonly flows: readonly FlowGraph[];
  readonly spec003Client?: TriggersClient | undefined;
  readonly onOpenSession?: ((sessionId: SessionId) => void) | undefined;
}

const OUTCOME: Readonly<Record<TriggerRunOutcome, { readonly label: MessageKey; readonly className: string }>> = {
  started: { label: 'triggersTab.outcome.started', className: 'bg-status-success' },
  queued: { label: 'triggersTab.outcome.queued', className: 'bg-status-running' },
  skipped_overlap: { label: 'triggersTab.outcome.skipped_overlap', className: 'bg-status-idle' },
  blocked_ceiling: { label: 'triggersTab.outcome.blocked_ceiling', className: 'bg-status-warning' },
  blocked_preflight: { label: 'triggersTab.outcome.blocked_preflight', className: 'bg-status-warning' },
  failed: { label: 'triggersTab.outcome.failed', className: 'bg-status-error' },
  missed: { label: 'triggersTab.outcome.missed', className: 'border border-status-accent bg-transparent' },
};

function describeKind(kind: TriggerKind): string {
  const locale = getLocale();
  switch (kind.kind) {
    case 'schedule': {
      if (kind.schedule.every === 'interval') return translate(locale, 'triggersTab.kind.interval', { n: kind.schedule.minutes });
      const days = (kind.schedule.weekdays ?? []).map((d) => translate(locale, `triggerEditor.day.${d}`));
      const daily = translate(locale, 'triggersTab.kind.daily', { at: kind.schedule.at_local });
      return days.length > 0 ? `${daily} (${days.join(', ')})` : daily;
    }
    case 'file_watch':
      return kind.pattern != null
        ? translate(locale, 'triggersTab.kind.fileMatching', { folder: kind.folder, pattern: kind.pattern })
        : translate(locale, 'triggersTab.kind.file', { folder: kind.folder });
    case 'local_call':
      return translate(locale, 'triggersTab.kind.local');
    default:
      return kind satisfies never;
  }
}

function countdown(ms: number): string {
  const locale = getLocale();
  const minutes = Math.ceil(ms / 60_000);
  if (minutes <= 1) return translate(locale, 'triggersTab.inUnderMinute');
  const h = Math.floor(minutes / 60);
  return h > 0
    ? translate(locale, 'triggersTab.inHours', { h, m: String(minutes % 60).padStart(2, '0') })
    : translate(locale, 'triggersTab.inMinutes', { m: minutes });
}

function draftOf(t: TriggerConfig, enabled: boolean): TriggerDraft {
  return { name: t.name, enabled, kind: t.kind, launch: t.launch, overlap: t.overlap ?? 'queue', daily_ceiling: t.daily_ceiling };
}

const errorText = (err: unknown): string => (err instanceof Error ? err.message : translate(getLocale(), 'triggersTab.noAnswer'));

export function TriggersTab(props: TriggersTabProps): ReactElement {
  const { project, flows, spec003Client: client, onOpenSession } = props;
  const { t: say, locale } = useI18n();
  const [triggers, setTriggers] = useState<readonly TriggerConfig[]>([]);
  const [runs, setRuns] = useState<Readonly<Record<TriggerId, readonly TriggerRunRecord[]>>>({});
  const [plans, setPlans] = useState<Readonly<Record<TriggerId, TriggerDryRun>>>({});
  const [previews, setPreviews] = useState<Readonly<Record<TriggerId, TriggerDryRun>>>({});
  const [notes, setNotes] = useState<Readonly<Record<TriggerId, string>>>({});
  const [editing, setEditing] = useState<TriggerConfig | 'new' | null>(null);
  const [deleting, setDeleting] = useState<TriggerConfig | null>(null);
  const [now, setNow] = useState(Date.now());
  // A trigger opened from Home or a session: scrolled into view, focused and marked once it is listed.
  const focusedTriggerId = useProjectStore((s) => s.focusedTriggerId);
  const [highlighted, setHighlighted] = useState<TriggerId | null>(null);
  useEffect(() => {
    if (focusedTriggerId === null || !triggers.some((t) => t.id === focusedTriggerId)) return;
    const card = document.getElementById(`trigger-card-${focusedTriggerId}`);
    card?.scrollIntoView({ block: 'center' });
    card?.focus();
    setHighlighted(focusedTriggerId);
    useProjectStore.getState().focusTrigger(null);
  }, [focusedTriggerId, triggers]);

  useEffect(() => {
    const timer = setInterval(() => { setNow(Date.now()); }, 15_000);
    return (): void => { clearInterval(timer); };
  }, []);

  const loadOne = useCallback(async (t: TriggerConfig): Promise<void> => {
    const list = (await client?.listTriggerRuns?.(t.id, 30)) ?? [];
    setRuns((r) => ({ ...r, [t.id]: list }));
    if (t.kind.kind === 'schedule' && client?.dryRunTrigger !== undefined) {
      const plan = await client.dryRunTrigger(t.id, {});
      setPlans((p) => ({ ...p, [t.id]: plan }));
    }
  }, [client]);

  const refresh = useCallback(async (): Promise<void> => {
    const list = (await client?.listProjectTriggers?.(project.id)) ?? [];
    setTriggers(list);
    await Promise.all(list.map(loadOne));
  }, [client, project.id, loadOne]);

  useEffect(() => { void refresh().catch(() => undefined); }, [refresh]);

  async function act(t: TriggerConfig, work: () => Promise<string | undefined>): Promise<void> {
    try {
      const note = await work();
      setNotes((n) => ({ ...n, [t.id]: note ?? '' }));
      await loadOne(t);
    } catch (err) {
      // A start refused for the disclaimer opens its dialog; that is the whole answer.
      if (useDisclaimerStore.getState().promptIfRequired(err)) return;
      setNotes((n) => ({ ...n, [t.id]: errorText(err) }));
    }
  }

  async function save(draft: TriggerDraft): Promise<void> {
    if (editing === 'new') await client?.createTrigger?.(project.id, draft);
    else if (editing !== null) await client?.updateTrigger?.(editing.id, draft);
    await refresh();
  }

  return (
    <section data-testid="triggers-tab" className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide" className="gap-4 [&>*]:max-w-5xl">
        <SectionHeading
          title={say('triggersTab.title')}
          count={triggers.length}
          hint={say('triggersTab.hint')}
          actions={
            <Button variant="primary" size="sm" testId="trigger-new" onClick={(): void => { setEditing('new'); }}>
              <Icon name="plus" className="size-3.5" aria-hidden="true" /> {say('triggerEditor.new')}
            </Button>
          }
        />
        {triggers.length === 0 ? (
          <Empty>
            <EmptyHeader>
              <EmptyTitle>{say('triggersTab.empty')}</EmptyTitle>
              <EmptyDescription>{say('triggersTab.emptyHint')}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : null}
        {triggers.map((t) => {
          const history = runs[t.id] ?? [];
          const next = (plans[t.id]?.next_fire_utc_ms ?? []).filter((ms) => ms > now).slice(0, 5);
          const preview = previews[t.id];
          const allowed = canEnableTrigger(t);
          const first = next[0];
          return (
            <section key={t.id} {...part('card', { state: highlighted === t.id ? 'attention' : undefined })} id={`trigger-card-${t.id}`} tabIndex={-1} data-testid={`trigger-${t.id}`} data-highlighted={highlighted === t.id ? 'true' : undefined} className={`flex flex-col gap-2 rounded-lg border bg-card p-4 text-xs focus-visible:outline-none ${highlighted === t.id ? 'border-primary ring-2 ring-ring/40' : 'border-border'}`}>
              <div className="flex flex-wrap items-center gap-3">
                <label className="inline-flex items-center gap-2" title={allowed ? undefined : say('triggersTab.needCeiling')}>
                  <input
                    {...part('switch')}
                    type="checkbox"
                    role="switch"
                    data-testid={`trigger-enabled-${t.id}`}
                    className="accent-primary"
                    checked={t.enabled}
                    disabled={!allowed}
                    onChange={(e): void => { const on = e.currentTarget.checked; void act(t, async () => { await client?.updateTrigger?.(t.id, draftOf(t, on)); await refresh(); return undefined; }); }}
                  />
                  <span className="text-sm font-medium text-card-foreground">{t.name}</span>
                </label>
                <span className="text-muted-foreground">{describeKind(t.kind)}</span>
                <span className="tabular-nums text-muted-foreground">{allowed ? say('triggersTab.upTo', { n: t.daily_ceiling }) : say('triggersTab.noCeiling')}</span>
                {history.some((r) => r.outcome === 'queued') ? (
                  <span data-testid={`trigger-waiting-${t.id}`} className="inline-flex items-center gap-1 text-status-running">
                    <Icon name="hourglass" className="size-3" aria-hidden="true" /> {say('triggersTab.waiting')}
                  </span>
                ) : null}
                <div className="ml-auto flex gap-1.5">
                  <Button variant="outline" size="sm" testId={`trigger-start-${t.id}`} disabled={!t.enabled} onClick={(): void => { void act(t, async () => { const r = await client?.runTrigger?.(t.id, { idempotency_key: `ui-${String(Date.now())}` }); return r === undefined ? undefined : translate(getLocale(), OUTCOME[r.outcome].label); }); }}>
                    <Icon name="play" className="size-3" aria-hidden="true" /> {say('triggersTab.startNow')}
                  </Button>
                  <Button variant="ghost" size="sm" testId={`trigger-try-${t.id}`} onClick={(): void => { void act(t, async () => { const d = await client?.dryRunTrigger?.(t.id, {}); if (d !== undefined) setPreviews((p) => ({ ...p, [t.id]: d })); return undefined; }); }}>{say('triggersTab.try')}</Button>
                  <ActionMenu ariaLabel={say('triggersTab.more', { name: t.name })} testId={`trigger-menu-${t.id}`} align="end">
                    <DropdownMenuItem testId={`trigger-edit-${t.id}`} onSelect={(): void => { setEditing(t); }}>{say('triggersTab.edit')}</DropdownMenuItem>
                    <DropdownMenuItem destructive testId={`trigger-delete-${t.id}`} onSelect={(): void => { setDeleting(t); }}>{say('triggersTab.delete')}</DropdownMenuItem>
                  </ActionMenu>
                </div>
              </div>
              {first !== undefined && t.enabled ? (
                <p data-testid={`trigger-next-${t.id}`} className="tabular-nums text-muted-foreground">
                  {`${say('triggersTab.next', { when: countdown(first - now) })} · `}
                  {next.map((ms) => new Date(ms).toLocaleString(locale, { weekday: 'short', hour: '2-digit', minute: '2-digit' })).join(' · ')}
                </p>
              ) : null}
              <div data-testid={`trigger-runs-${t.id}`} className="flex flex-wrap items-center gap-1" aria-label={say('triggersTab.history')}>
                {history.map((r) => {
                  const look = OUTCOME[r.outcome];
                  const title = `${new Date(r.fired_at_utc_ms).toLocaleString(locale)} · ${say(look.label)}${r.detail != null ? ` · ${r.detail}` : ''}`;
                  const sid = r.session_id;
                  return sid != null ? (
                    <button key={r.idempotency_key} {...part('chip')} type="button" title={title} aria-label={title} data-outcome={r.outcome} data-testid={`trigger-run-link-${sid}`} className={`size-3 cursor-pointer rounded-sm ${look.className}`} onClick={(): void => { onOpenSession?.(sid); }} />
                  ) : (
                    <span key={r.idempotency_key} title={title} aria-label={title} data-outcome={r.outcome} className={`size-3 rounded-sm ${look.className}`} />
                  );
                })}
                {history.length === 0 ? <span className="text-muted-foreground">{say('triggersTab.noStarts')}</span> : null}
              </div>
              {preview !== undefined ? (
                <div {...part('well')} data-testid={`trigger-preview-${t.id}`} className="rounded-md border border-border bg-muted p-2">
                  <p className="font-medium text-foreground">{`${preview.outcome != null ? say('triggersTab.would', { what: say(OUTCOME[preview.outcome].label).toLowerCase() }) : say('triggersTab.wouldNot')}${preview.detail != null ? `: ${preview.detail}` : ''}`}</p>
                  <p className="text-muted-foreground">{say('triggersTab.session', { title: preview.launch.title })}</p>
                  {preview.launch.brief.length > 0 ? <p className="line-clamp-3 whitespace-pre-wrap text-muted-foreground">{preview.launch.brief}</p> : null}
                </div>
              ) : null}
              {(notes[t.id] ?? '').length > 0 ? <p role="status" data-testid={`trigger-note-${t.id}`} className="text-muted-foreground">{notes[t.id]}</p> : null}
            </section>
          );
        })}
      </PageContainer>
      <AlertDialog open={deleting !== null} onOpenChange={(open): void => { if (!open) setDeleting(null); }}>
        <AlertDialogContent testId="trigger-delete-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{say('triggersTab.deleteTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{say('triggersTab.deleteLead', { name: deleting?.name ?? '' })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" onClick={(): void => { setDeleting(null); }}>{say('ui.common.cancel')}</Button>
            <Button variant="destructive" size="sm" testId="trigger-delete-confirm" onClick={(): void => { const t = deleting; setDeleting(null); if (t !== null) void act(t, async () => { await client?.deleteTrigger?.(t.id); await refresh(); return undefined; }); }}>{say('triggersTab.delete')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {editing !== null ? (
        <TriggerEditorModal trigger={editing === 'new' ? null : editing} flows={flows} onSave={save} onClose={(): void => { setEditing(null); }} />
      ) : null}
    </section>
  );
}
