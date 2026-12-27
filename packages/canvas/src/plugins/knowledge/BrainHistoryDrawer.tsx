import type { ReactElement } from 'react';
import type { PluginToolResult, Value } from '@prometheon/contracts';
import { Badge, Button, DrawerShell, getLocale, translate, useI18n } from '@prometheon/ui';
import { RotateCcw } from 'lucide-react';

export interface BrainActor {
  readonly kind: 'agent' | 'user' | 'system';
  readonly session_id?: string | undefined;
  readonly run_id?: string | undefined;
  readonly node_id?: string | undefined;
  readonly agent_id?: string | undefined;
  readonly turn_id?: string | undefined;
  readonly label?: string | undefined;
}
export interface BrainSnapshotValue { readonly value: Value; readonly seq: number; readonly written_at_utc_ms: number; readonly actor: BrainActor; }
export interface BrainSnapshot { readonly last_seq: number; readonly values: Readonly<Record<string, BrainSnapshotValue>>; }
export interface BrainWriteEntry {
  readonly seq: number; readonly op: 'write'; readonly name: string; readonly value: Value;
  readonly written_at_utc_ms: number; readonly actor: BrainActor; readonly undone: boolean;
}
export interface BrainClearScope { readonly name?: string | undefined; readonly prefix?: string | undefined; }
export interface BrainClearEntry {
  readonly seq: number; readonly op: 'clear'; readonly scope: BrainClearScope;
  readonly cleared_names: readonly string[]; readonly written_at_utc_ms: number; readonly actor: BrainActor;
}
export type BrainHistoryEntry = BrainWriteEntry | BrainClearEntry;
export interface BrainHistory { readonly last_seq: number; readonly entries: readonly BrainHistoryEntry[]; }

export const BRAIN_STATE_NAME_RE: RegExp = /^[a-z0-9_]+(?:\.[a-z0-9_]+){0,4}$/;
export const EMPTY_BRAIN_ENTRIES: readonly BrainHistoryEntry[] = [];

type JsonRecord = { readonly [key: string]: Value };
const asRec = (v: Value | undefined): JsonRecord | null => typeof v === 'object' && v !== null && !Array.isArray(v) ? v : null;
const asStr = (v: Value | undefined): string | undefined => typeof v === 'string' && v.length > 0 ? v : undefined;
const asNum = (v: Value | undefined): number | undefined => typeof v === 'number' && Number.isFinite(v) ? v : undefined;

function parseActor(raw: Value | undefined): BrainActor {
  const r = asRec(raw);
  if (r === null) return { kind: 'user' };
  const k = r['kind'];
  const kind: BrainActor['kind'] = k === 'agent' || k === 'user' || k === 'system' ? k : 'user';
  const session_id = asStr(r['session_id']), run_id = asStr(r['run_id']), node_id = asStr(r['node_id']);
  const agent_id = asStr(r['agent_id']), turn_id = asStr(r['turn_id']), label = asStr(r['label']);
  return {
    kind,
    ...(session_id !== undefined ? { session_id } : {}), ...(run_id !== undefined ? { run_id } : {}),
    ...(node_id !== undefined ? { node_id } : {}), ...(agent_id !== undefined ? { agent_id } : {}),
    ...(turn_id !== undefined ? { turn_id } : {}), ...(label !== undefined ? { label } : {}),
  };
}

export function parseBrainSnapshot(raw: Value | null): BrainSnapshot {
  const r = raw === null ? null : asRec(raw);
  const valuesRec = r !== null ? asRec(r['values']) : null;
  const values: Record<string, BrainSnapshotValue> = {};
  if (valuesRec !== null) {
    for (const [name, item] of Object.entries(valuesRec)) {
      const e = asRec(item);
      const seq = e !== null ? asNum(e['seq']) : undefined;
      const writtenAt = e !== null ? asNum(e['written_at_utc_ms']) : undefined;
      if (e === null || seq === undefined || writtenAt === undefined) continue;
      values[name] = { value: e['value'] ?? null, seq, written_at_utc_ms: writtenAt, actor: parseActor(e['actor']) };
    }
  }
  return { last_seq: r !== null ? (asNum(r['last_seq']) ?? 0) : 0, values };
}

export function parseBrainHistory(raw: Value | null): BrainHistory {
  const r = raw === null ? null : asRec(raw);
  const rawEntries = r !== null ? r['entries'] : undefined;
  const entries: BrainHistoryEntry[] = [];
  if (Array.isArray(rawEntries)) {
    for (const item of rawEntries) {
      const e = asRec(item);
      const seq = e !== null ? asNum(e['seq']) : undefined;
      const writtenAt = e !== null ? asNum(e['written_at_utc_ms']) : undefined;
      if (e === null || seq === undefined || writtenAt === undefined) continue;
      if (e['op'] === 'write') {
        const name = asStr(e['name']);
        if (name !== undefined) {
          entries.push({ seq, op: 'write', name, value: e['value'] ?? null, written_at_utc_ms: writtenAt, actor: parseActor(e['actor']), undone: e['undone'] === true });
        }
      } else if (e['op'] === 'clear') {
        const sc = asRec(e['scope']);
        const scopeName = sc !== null ? asStr(sc['name']) : undefined;
        const scopePrefix = sc !== null ? asStr(sc['prefix']) : undefined;
        const cleared = Array.isArray(e['cleared_names']) ? e['cleared_names'].filter((n): n is string => typeof n === 'string') : [];
        entries.push({
          seq, op: 'clear',
          scope: { ...(scopeName !== undefined ? { name: scopeName } : {}), ...(scopePrefix !== undefined ? { prefix: scopePrefix } : {}) },
          cleared_names: cleared, written_at_utc_ms: writtenAt, actor: parseActor(e['actor']),
        });
      }
    }
  }
  return { last_seq: r !== null ? (asNum(r['last_seq']) ?? 0) : 0, entries };
}

export function matchesBrainPrefix(name: string, prefix: string): boolean {
  const trimmed = prefix.trim();
  return trimmed.length === 0 || name === trimmed || name.startsWith(`${trimmed}.`);
}

export function clearAffectsName(scope: BrainClearScope, name: string): boolean {
  if (scope.name !== undefined) return name === scope.name;
  return scope.prefix !== undefined && scope.prefix.length > 0 && matchesBrainPrefix(name, scope.prefix);
}

export function isNewestActiveWrite(entries: readonly BrainHistoryEntry[], target: BrainWriteEntry): boolean {
  if (target.undone) return false;
  for (const e of entries) {
    if (e.seq <= target.seq) continue;
    if ((e.op === 'write' && !e.undone && e.name === target.name) || (e.op === 'clear' && clearAffectsName(e.scope, target.name))) return false;
  }
  return true;
}

export function formatBrainWriter(actor: BrainActor): string {
  if (actor.label !== undefined) return actor.label;
  if (actor.agent_id !== undefined && actor.node_id !== undefined) return `${actor.agent_id} (${actor.node_id})`;
  return actor.agent_id ?? actor.node_id ?? actor.kind;
}

export function formatBrainTimestamp(ms: number): string {
  if (!Number.isFinite(ms)) return '—';
  const iso = new Date(ms).toISOString();
  return `${iso.slice(0, 10)} ${iso.slice(11, 19)} UTC`;
}

export function formatBrainValue(value: Value): string {
  if (typeof value === 'string') return value;
  try { return JSON.stringify(value); } catch { return '[unserializable]'; }
}

export function extractActionError(result: PluginToolResult): string | null {
  if (result.outcome === 'ok' && !result.is_error) return null;
  if (result.outcome === 'failed') return result.message;
  const locale = getLocale();
  if (result.outcome === 'timed_out') return translate(locale, 'brain.action.timedOut');
  if (result.outcome === 'cancelled') return translate(locale, 'brain.action.cancelled');
  if (result.outcome === 'output_too_large') return translate(locale, 'brain.action.tooLarge');
  if (typeof result.content === 'string' && result.content.length > 0) return result.content;
  const rec = asRec(result.content ?? undefined);
  return (rec !== null ? asStr(rec['message']) : undefined) ?? translate(locale, 'brain.action.failed');
}

export interface BrainHistoryDrawerProps {
  readonly name: string;
  readonly entries: readonly BrainHistoryEntry[];
  readonly busySeq: number | null;
  readonly onUndo: (name: string, seq: number) => void;
  readonly onClose: () => void;
}

export function BrainHistoryDrawer(props: BrainHistoryDrawerProps): ReactElement {
  const { name, entries, busySeq, onUndo, onClose } = props;
  const relevant = entries
    .filter((e) => (e.op === 'write' ? e.name === name : clearAffectsName(e.scope, name)))
    .sort((a, b) => b.seq - a.seq);
  const { t } = useI18n();

  return (
    <div className="fixed inset-y-0 right-0 z-40 flex max-w-full" data-testid="brain-history-drawer-overlay">
      <DrawerShell title={t('brain.history')} subtitle={name} onClose={onClose} testId="brain-history-drawer" defaultWidth={440}>
        {relevant.length === 0 ? (
          <p className="text-xs text-muted-foreground">{t('brain.noHistory')}</p>
        ) : (
          <ol className="flex flex-col gap-3" data-testid="brain-history-list">
            {relevant.map((entry) => {
              if (entry.op === 'clear') {
                const scopeLabel = entry.scope.name !== undefined ? t('brain.scopeName', { name: entry.scope.name }) : t('brain.scopePrefix', { prefix: entry.scope.prefix ?? '' });
                return (
                  <li key={`clear-${String(entry.seq)}`} data-testid={`brain-history-entry-${String(entry.seq)}`} className="rounded-lg border border-border bg-muted/40 p-3 text-xs">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5">
                        <Badge tone="warning">{t('brain.cleared')}</Badge>
                        <span className="font-mono text-muted-foreground tabular-nums">#{entry.seq}</span>
                      </div>
                      <span className="text-[11px] text-muted-foreground tabular-nums">{formatBrainTimestamp(entry.written_at_utc_ms)}</span>
                    </div>
                    <p className="mt-2 font-mono text-[11px] text-foreground">{t('brain.scope', { scope: scopeLabel })}</p>
                    <p className="mt-1 text-[11px] text-muted-foreground">{t('brain.actor', { actor: formatBrainWriter(entry.actor) })}</p>
                  </li>
                );
              }
              const canUndo = isNewestActiveWrite(entries, entry);
              return (
                <li key={`write-${String(entry.seq)}`} data-testid={`brain-history-entry-${String(entry.seq)}`} className="rounded-lg border border-border bg-card p-3 text-xs shadow-card">
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="font-mono font-medium text-card-foreground tabular-nums">#{entry.seq}</span>
                      {entry.undone ? (
                        <Badge tone="warning" testId={`brain-history-undone-${String(entry.seq)}`}>{t('brain.undone')}</Badge>
                      ) : canUndo ? (
                        <Badge tone="success">{t('brain.active')}</Badge>
                      ) : (
                        <Badge tone="neutral">{t('brain.superseded')}</Badge>
                      )}
                    </div>
                    <div className="flex items-center gap-2">
                      <span className="text-[11px] text-muted-foreground tabular-nums">{formatBrainTimestamp(entry.written_at_utc_ms)}</span>
                      {canUndo ? (
                        <Button variant="outline" size="xs" disabled={busySeq !== null} testId={`brain-history-undo-${String(entry.seq)}`} onClick={(): void => { onUndo(entry.name, entry.seq); }}>
                          <RotateCcw aria-hidden="true" />
                          {t('brain.undo')}
                        </Button>
                      ) : null}
                    </div>
                  </div>
                  <pre className="mt-2 max-h-32 overflow-auto rounded-md border border-border bg-muted/50 px-2.5 py-2 font-mono text-[11px] text-foreground whitespace-pre-wrap break-all">
                    {formatBrainValue(entry.value)}
                  </pre>
                  <dl className="mt-2 grid grid-cols-2 gap-x-3 gap-y-1 text-[11px]">
                    <div className="flex min-w-0 items-center gap-1"><dt className="text-muted-foreground">{t('brain.agent')}</dt><dd className="truncate font-mono text-foreground">{entry.actor.agent_id ?? entry.actor.kind}</dd></div>
                    <div className="flex min-w-0 items-center gap-1"><dt className="text-muted-foreground">{t('brain.node')}</dt><dd className="truncate font-mono text-foreground">{entry.actor.node_id ?? '—'}</dd></div>
                    <div className="flex min-w-0 items-center gap-1"><dt className="text-muted-foreground">{t('brain.session')}</dt><dd className="truncate font-mono text-foreground">{entry.actor.session_id ?? '—'}</dd></div>
                    <div className="flex min-w-0 items-center gap-1"><dt className="text-muted-foreground">{t('brain.turn')}</dt><dd className="truncate font-mono text-foreground">{entry.actor.turn_id ?? '—'}</dd></div>
                  </dl>
                </li>
              );
            })}
          </ol>
        )}
      </DrawerShell>
    </div>
  );
}
