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
  PageContainer,
  SectionHeading,
} from '@prometheon/ui';
import { Hourglass, Play, Plus } from 'lucide-react';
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

const OUTCOME: Readonly<Record<TriggerRunOutcome, { readonly label: string; readonly className: string }>> = {
  started: { label: 'Started', className: 'bg-status-success' },
  queued: { label: 'Waiting for the earlier session', className: 'bg-status-running' },
  skipped_overlap: { label: 'Skipped: earlier session still running', className: 'bg-status-idle' },
  blocked_ceiling: { label: 'Held back: daily ceiling reached', className: 'bg-status-warning' },
  blocked_preflight: { label: 'Held back: checks before launch failed', className: 'bg-status-warning' },
  failed: { label: 'Failed', className: 'bg-status-error' },
  missed: { label: 'Missed while asleep or closed', className: 'border border-status-accent bg-transparent' },
};

function describeKind(kind: TriggerKind): string {
  switch (kind.kind) {
    case 'schedule':
      return kind.schedule.every === 'interval'
        ? `Every ${String(kind.schedule.minutes)} min`
        : `Daily at ${kind.schedule.at_local}${(kind.schedule.weekdays ?? []).length > 0 ? ` (${(kind.schedule.weekdays ?? []).join(', ')})` : ''}`;
    case 'file_watch':
      return `New file in ${kind.folder}${kind.pattern != null ? ` matching ${kind.pattern}` : ''}`;
    case 'local_call':
      return 'Local call (API or command line)';
    default:
      return kind satisfies never;
  }
}

function countdown(ms: number): string {
  const minutes = Math.ceil(ms / 60_000);
  if (minutes <= 1) return 'in under a minute';
  const h = Math.floor(minutes / 60);
  return h > 0 ? `in ${String(h)}h ${String(minutes % 60).padStart(2, '0')}m` : `in ${String(minutes)}m`;
}

function draftOf(t: TriggerConfig, enabled: boolean): TriggerDraft {
  return { name: t.name, enabled, kind: t.kind, launch: t.launch, overlap: t.overlap ?? 'queue', daily_ceiling: t.daily_ceiling };
}

const errorText = (err: unknown): string => (err instanceof Error ? err.message : 'The daemon did not answer.');

export function TriggersTab(props: TriggersTabProps): ReactElement {
  const { project, flows, spec003Client: client, onOpenSession } = props;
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
    <section data-testid="triggers-tab" className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide" className="gap-4 [&>*]:max-w-5xl">
        <SectionHeading
          title="Triggers"
          count={triggers.length}
          hint="Start sessions on a schedule, when a file is dropped, or when called from this computer. While an emergency stop holds triggers back, Start now is refused."
          actions={
            <Button variant="primary" size="sm" testId="trigger-new" onClick={(): void => { setEditing('new'); }}>
              <Plus className="size-3.5" aria-hidden="true" /> New trigger
            </Button>
          }
        />
        {triggers.length === 0 ? (
          <Empty>
            <EmptyHeader>
              <EmptyTitle>No triggers yet</EmptyTitle>
              <EmptyDescription>A trigger starts a session of this project by itself, up to its daily ceiling.</EmptyDescription>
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
            <section key={t.id} id={`trigger-card-${t.id}`} tabIndex={-1} data-testid={`trigger-${t.id}`} data-highlighted={highlighted === t.id ? 'true' : undefined} className={`flex flex-col gap-2 rounded-lg border bg-card p-4 text-xs focus-visible:outline-none ${highlighted === t.id ? 'border-primary ring-2 ring-ring/40' : 'border-border'}`}>
              <div className="flex flex-wrap items-center gap-3">
                <label className="inline-flex items-center gap-2" title={allowed ? undefined : 'Set a daily ceiling of at least 1 to turn it on.'}>
                  <input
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
                <span className="tabular-nums text-muted-foreground">{allowed ? `Up to ${String(t.daily_ceiling)} a day` : 'No daily ceiling: stays off'}</span>
                {history.some((r) => r.outcome === 'queued') ? (
                  <span data-testid={`trigger-waiting-${t.id}`} className="inline-flex items-center gap-1 text-status-running">
                    <Hourglass className="size-3" aria-hidden="true" /> A start is waiting for the earlier session
                  </span>
                ) : null}
                <div className="ml-auto flex gap-1.5">
                  <Button variant="outline" size="sm" testId={`trigger-start-${t.id}`} disabled={!t.enabled} onClick={(): void => { void act(t, async () => { const r = await client?.runTrigger?.(t.id, { idempotency_key: `ui-${String(Date.now())}` }); return r === undefined ? undefined : OUTCOME[r.outcome].label; }); }}>
                    <Play className="size-3" aria-hidden="true" /> Start now
                  </Button>
                  <Button variant="ghost" size="sm" testId={`trigger-try-${t.id}`} onClick={(): void => { void act(t, async () => { const d = await client?.dryRunTrigger?.(t.id, {}); if (d !== undefined) setPreviews((p) => ({ ...p, [t.id]: d })); return undefined; }); }}>Try it</Button>
                  <ActionMenu ariaLabel={`More actions for ${t.name}`} testId={`trigger-menu-${t.id}`} align="end">
                    <DropdownMenuItem testId={`trigger-edit-${t.id}`} onSelect={(): void => { setEditing(t); }}>Edit</DropdownMenuItem>
                    <DropdownMenuItem destructive testId={`trigger-delete-${t.id}`} onSelect={(): void => { setDeleting(t); }}>Delete</DropdownMenuItem>
                  </ActionMenu>
                </div>
              </div>
              {first !== undefined && t.enabled ? (
                <p data-testid={`trigger-next-${t.id}`} className="tabular-nums text-muted-foreground">
                  {`Next start ${countdown(first - now)} · `}
                  {next.map((ms) => new Date(ms).toLocaleString([], { weekday: 'short', hour: '2-digit', minute: '2-digit' })).join(' · ')}
                </p>
              ) : null}
              <div data-testid={`trigger-runs-${t.id}`} className="flex flex-wrap items-center gap-1" aria-label="Last 30 starts, newest first">
                {history.map((r) => {
                  const look = OUTCOME[r.outcome];
                  const title = `${new Date(r.fired_at_utc_ms).toLocaleString()} · ${look.label}${r.detail != null ? ` · ${r.detail}` : ''}`;
                  const sid = r.session_id;
                  return sid != null ? (
                    <button key={r.idempotency_key} type="button" title={title} aria-label={title} data-outcome={r.outcome} data-testid={`trigger-run-link-${sid}`} className={`size-3 cursor-pointer rounded-sm ${look.className}`} onClick={(): void => { onOpenSession?.(sid); }} />
                  ) : (
                    <span key={r.idempotency_key} title={title} aria-label={title} data-outcome={r.outcome} className={`size-3 rounded-sm ${look.className}`} />
                  );
                })}
                {history.length === 0 ? <span className="text-muted-foreground">No starts yet</span> : null}
              </div>
              {preview !== undefined ? (
                <div data-testid={`trigger-preview-${t.id}`} className="rounded-md border border-border bg-muted p-2">
                  <p className="font-medium text-foreground">{`Would ${preview.outcome != null ? OUTCOME[preview.outcome].label.toLowerCase() : 'not start'}${preview.detail != null ? `: ${preview.detail}` : ''}`}</p>
                  <p className="text-muted-foreground">{`Session “${preview.launch.title}”`}</p>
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
            <AlertDialogTitle>Delete this trigger?</AlertDialogTitle>
            <AlertDialogDescription>{`"${deleting?.name ?? ''}" stops starting sessions. Sessions it already started stay.`}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" onClick={(): void => { setDeleting(null); }}>Cancel</Button>
            <Button variant="destructive" size="sm" testId="trigger-delete-confirm" onClick={(): void => { const t = deleting; setDeleting(null); if (t !== null) void act(t, async () => { await client?.deleteTrigger?.(t.id); await refresh(); return undefined; }); }}>Delete</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {editing !== null ? (
        <TriggerEditorModal trigger={editing === 'new' ? null : editing} flows={flows} onSave={save} onClose={(): void => { setEditing(null); }} />
      ) : null}
    </section>
  );
}
