import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSurfaceProps } from '@prometheon/contracts';
import { Badge, Button, ErrorBanner, Panel, formatNumber, getLocale, translate, useI18n } from '@prometheon/ui';
import { RotateCcw } from 'lucide-react';
import {
  EMPTY_BRAIN_ENTRIES, extractActionError, formatBrainTimestamp, formatBrainValue, formatBrainWriter,
  isNewestActiveWrite, parseBrainHistory,
} from './BrainHistoryDrawer';
import type { BrainHistory, BrainWriteEntry } from './BrainHistoryDrawer';

export function TurnBrainWrites(props: PluginSurfaceProps): ReactElement | null {
  const { host, scope } = props;
  const [history, setHistory] = useState<BrainHistory | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busySeq, setBusySeq] = useState<number | null>(null);
  const [reloadNonce, setReloadNonce] = useState<number>(0);
  const { locale } = useI18n();

  const sessionId = scope.kind === 'session' ? scope.sessionId : null;
  const turnId = scope.kind === 'session' ? scope.turnId : undefined;
  const loadJson = host.loadJson;
  const refreshTick = host.refreshTick ?? 0;

  useEffect(() => {
    let active = true;
    const triggerKey = refreshTick + reloadNonce;
    if (sessionId === null || loadJson === undefined) return undefined;
    void loadJson('brain/history.json')
      .then((raw) => {
        if (!active || triggerKey < 0) return;
        setError(null);
        setHistory(parseBrainHistory(raw));
      })
      .catch((err: unknown) => {
        if (!active) return;
        setError(err instanceof Error ? err.message : translate(getLocale(), 'brain.loadWritesFailed'));
      });
    return (): void => { active = false; };
  }, [loadJson, sessionId, refreshTick, reloadNonce]);

  const entries = history?.entries ?? EMPTY_BRAIN_ENTRIES;

  const turnWrites = useMemo<readonly BrainWriteEntry[]>(() => {
    if (sessionId === null) return [];
    return entries
      .filter((entry): entry is BrainWriteEntry => {
        if (entry.op !== 'write' || entry.actor.session_id !== sessionId) return false;
        return turnId === undefined || turnId.length === 0 || entry.actor.turn_id === turnId;
      })
      .sort((a, b) => b.seq - a.seq);
  }, [entries, sessionId, turnId]);

  const handleUndo = useCallback(async (name: string, seq: number): Promise<void> => {
    setBusySeq(seq);
    setError(null);
    try {
      const errMsg = extractActionError(await host.runAction('brain_undo', { name, seq }));
      if (errMsg !== null) { setError(errMsg); return; }
      setReloadNonce((n) => n + 1);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : translate(getLocale(), 'brain.undoFailed'));
    } finally {
      setBusySeq(null);
    }
  }, [host]);

  if (sessionId === null || (turnWrites.length === 0 && error === null)) {
    return null;
  }

  return (
    <Panel testId="turn-brain-writes" className="flex flex-col gap-2.5 p-3">
      <div className="flex items-center justify-between gap-2">
        <h4 className="text-xs font-semibold tracking-tight text-card-foreground">{translate(locale, 'brain.writes')}</h4>
        <Badge tone="neutral" className="tabular-nums" testId="turn-brain-writes-count">{formatNumber(turnWrites.length, locale)}</Badge>
      </div>
      {error !== null ? <ErrorBanner messages={[error]} /> : null}
      {turnWrites.length > 0 ? (
        <ul className="flex flex-col gap-2" data-testid="turn-brain-writes-list">
          {turnWrites.map((entry) => {
            const canUndo = isNewestActiveWrite(entries, entry);
            return (
              <li key={`turn-write-${String(entry.seq)}`} data-testid={`turn-brain-write-${String(entry.seq)}`} className="flex flex-wrap items-start justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 text-xs">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-mono font-medium text-card-foreground">{entry.name}</span>
                    <span className="font-mono text-[11px] text-muted-foreground tabular-nums">#{entry.seq}</span>
                    {entry.undone ? <Badge tone="warning" testId={`turn-brain-write-undone-${String(entry.seq)}`}>{translate(locale, 'brain.undone')}</Badge> : null}
                  </div>
                  <p className="mt-1 truncate font-mono text-[11px] text-foreground">{formatBrainValue(entry.value)}</p>
                  <p className="mt-1 text-[11px] text-muted-foreground tabular-nums">
                    {formatBrainWriter(entry.actor)} · {formatBrainTimestamp(entry.written_at_utc_ms)}
                  </p>
                </div>
                {canUndo ? (
                  <Button variant="outline" size="xs" disabled={busySeq !== null} testId={`turn-brain-write-undo-${String(entry.seq)}`} onClick={(): void => { void handleUndo(entry.name, entry.seq); }}>
                    <RotateCcw aria-hidden="true" />
                    {translate(locale, 'brain.undo')}
                  </Button>
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}
    </Panel>
  );
}
