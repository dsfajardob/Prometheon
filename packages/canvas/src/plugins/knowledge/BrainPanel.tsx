import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSurfaceProps } from '@prometheon/contracts';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
  ErrorBanner,
  Field,
  FieldDescription,
  FieldLabel,
  Icon,
  Input,
  Panel,
  ToggleGroup,
  ToggleGroupItem,
  formatNumber,
  getLocale,
  translate,
  useI18n,
} from '@prometheon/ui';
import {
  BRAIN_STATE_NAME_RE, BrainHistoryDrawer, EMPTY_BRAIN_ENTRIES, extractActionError, formatBrainTimestamp,
  formatBrainValue, formatBrainWriter, isNewestActiveWrite, matchesBrainPrefix, parseBrainHistory, parseBrainSnapshot,
} from './BrainHistoryDrawer';
import type { BrainHistory, BrainSnapshot, BrainSnapshotValue, BrainWriteEntry } from './BrainHistoryDrawer';

type ClearMode = 'name' | 'prefix';
interface BrainRow {
  readonly name: string;
  readonly snapshot: BrainSnapshotValue;
  readonly canUndo: boolean;
}

export function BrainPanel(props: PluginSurfaceProps): ReactElement {
  const { host } = props;
  const [snapshot, setSnapshot] = useState<BrainSnapshot | null>(null);
  const [history, setHistory] = useState<BrainHistory | null>(null);
  const loadJson = host.loadJson;
  const refreshTick = host.refreshTick ?? 0;
  const [loading, setLoading] = useState<boolean>(loadJson !== undefined);
  const [error, setError] = useState<string | null>(null);
  const [prefixFilter, setPrefixFilter] = useState<string>('');
  const [selectedName, setSelectedName] = useState<string | null>(null);
  const [busySeq, setBusySeq] = useState<number | null>(null);
  const [clearOpen, setClearOpen] = useState<boolean>(false);
  const [clearMode, setClearMode] = useState<ClearMode>('name');
  const [clearScopeInput, setClearScopeInput] = useState<string>('');
  const [clearing, setClearing] = useState<boolean>(false);
  const [reloadNonce, setReloadNonce] = useState<number>(0);
  const { locale, t } = useI18n();

  useEffect(() => {
    let active = true;
    const triggerKey = refreshTick + reloadNonce;
    if (loadJson === undefined) return undefined;
    void Promise.all([loadJson('brain/state.json'), loadJson('brain/history.json')])
      .then(([rawState, rawHistory]) => {
        if (!active || triggerKey < 0) return;
        setError(null);
        setSnapshot(parseBrainSnapshot(rawState));
        setHistory(parseBrainHistory(rawHistory));
      })
      .catch((err: unknown) => { if (active) setError(err instanceof Error ? err.message : translate(getLocale(), 'brain.loadFailed')); })
      .finally(() => { if (active) setLoading(false); });
    return (): void => { active = false; };
  }, [loadJson, refreshTick, reloadNonce]);

  const historyEntries = history?.entries ?? EMPTY_BRAIN_ENTRIES;

  const rows = useMemo<readonly BrainRow[]>(() => {
    if (snapshot === null) return [];
    const writesBySeq = new Map<number, BrainWriteEntry>();
    for (const entry of historyEntries) {
      if (entry.op === 'write') writesBySeq.set(entry.seq, entry);
    }
    return Object.entries(snapshot.values)
      .filter(([name]) => matchesBrainPrefix(name, prefixFilter))
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([name, entry]) => {
        const writeEntry = writesBySeq.get(entry.seq);
        const canUndo = writeEntry !== undefined ? isNewestActiveWrite(historyEntries, writeEntry) : true;
        return { name, snapshot: entry, canUndo };
      });
  }, [historyEntries, prefixFilter, snapshot]);

  const handleUndo = useCallback(async (name: string, seq: number): Promise<void> => {
    setBusySeq(seq);
    setError(null);
    try {
      const errMsg = extractActionError(await host.runAction('brain_undo', { name, seq }));
      if (errMsg !== null) { setError(errMsg); return; }
      setReloadNonce((n) => n + 1);
    } catch (err: unknown) { setError(err instanceof Error ? err.message : translate(getLocale(), 'brain.undoFailed')); }
    finally { setBusySeq(null); }
  }, [host]);

  const trimmedClearScope = clearScopeInput.trim();
  const clearScopeValid = trimmedClearScope.length > 0 && BRAIN_STATE_NAME_RE.test(trimmedClearScope);

  const handleConfirmClear = useCallback(async (): Promise<void> => {
    if (!clearScopeValid) return;
    setClearing(true);
    setError(null);
    try {
      const args = clearMode === 'name' ? { name: trimmedClearScope } : { prefix: trimmedClearScope };
      const errMsg = extractActionError(await host.runAction('brain_clear', args));
      if (errMsg !== null) { setError(errMsg); return; }
      setClearOpen(false);
      setClearScopeInput('');
      setReloadNonce((n) => n + 1);
    } catch (err: unknown) { setError(err instanceof Error ? err.message : translate(getLocale(), 'brain.clearFailed')); }
    finally { setClearing(false); }
  }, [clearMode, clearScopeValid, host, trimmedClearScope]);

  const displayError = error ?? (loadJson === undefined ? t('brain.unavailable') : null);
  const totalCount = snapshot !== null ? Object.keys(snapshot.values).length : 0;

  return (
    <Panel testId="brain-panel" className="flex flex-col gap-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <h3 className="text-sm font-semibold tracking-tight text-card-foreground">{t('brain.title')}</h3>
          <Badge tone="neutral" className="tabular-nums" testId="brain-state-count">
            {formatNumber(rows.length, locale)}
            {prefixFilter.trim().length > 0 ? ` / ${formatNumber(totalCount, locale)}` : ''}
          </Badge>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative w-56">
            <Icon name="search" aria-hidden="true" className="pointer-events-none absolute left-2.5 top-2 size-3.5 text-muted-foreground" />
            <Input type="search" value={prefixFilter} onChange={(e): void => { setPrefixFilter(e.target.value); }} placeholder={t('brain.filterPlaceholder')} ariaLabel={t('brain.filterLabel')} testId="brain-prefix-filter" className="pl-8" />
          </div>
          <Button variant="outline" size="sm" testId="brain-clear-open" onClick={(): void => {
            const trimmed = prefixFilter.trim();
            setClearMode(trimmed.length > 0 ? 'prefix' : 'name');
            setClearScopeInput(trimmed.length > 0 ? trimmed : (selectedName ?? ''));
            setClearOpen(true);
          }}>
            <Icon name="trash-2" aria-hidden="true" />
            {t('brain.clear')}
          </Button>
        </div>
      </div>

      {displayError !== null ? <ErrorBanner messages={[displayError]} /> : null}

      {loading && snapshot === null ? (
        <p className="py-6 text-center text-xs text-muted-foreground">{t('brain.loading')}</p>
      ) : rows.length === 0 ? (
        <Empty testId="brain-empty">
          <EmptyHeader>
            <EmptyTitle>{t(totalCount === 0 ? 'brain.emptyTitle' : 'brain.noMatchTitle')}</EmptyTitle>
            <EmptyDescription>
              {t(totalCount === 0 ? 'brain.emptyBody' : 'brain.noMatchBody')}
            </EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <div className="overflow-x-auto rounded-lg border border-border">
          <table className="w-full border-collapse text-left text-xs" data-testid="brain-state-table">
            <thead>
              <tr className="border-b border-border bg-muted/50 text-2xs font-medium text-muted-foreground">
                <th className="px-3 py-2">{t('brain.col.name')}</th>
                <th className="px-3 py-2">{t('brain.col.value')}</th>
                <th className="px-3 py-2">{t('brain.col.writer')}</th>
                <th className="px-3 py-2">{t('brain.col.updated')}</th>
                <th className="px-3 py-2 text-right">{t('brain.col.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-border bg-card">
              {rows.map((row) => (
                <tr key={row.name} data-testid={`brain-row-${row.name}`} onClick={(): void => { setSelectedName(row.name); }} className="cursor-pointer transition-colors hover:bg-accent/50">
                  <td className="px-3 py-2 align-top font-mono font-medium text-card-foreground">
                    <div className="flex items-center gap-1.5">
                      <span>{row.name}</span>
                      <span className="text-3xs font-normal text-muted-foreground tabular-nums">#{row.snapshot.seq}</span>
                    </div>
                  </td>
                  <td className="max-w-xs px-3 py-2 align-top font-mono text-2xs text-foreground">
                    <span className="block truncate" title={formatBrainValue(row.snapshot.value)}>{formatBrainValue(row.snapshot.value)}</span>
                  </td>
                  <td className="px-3 py-2 align-top text-muted-foreground">{formatBrainWriter(row.snapshot.actor)}</td>
                  <td className="px-3 py-2 align-top text-muted-foreground tabular-nums whitespace-nowrap">{formatBrainTimestamp(row.snapshot.written_at_utc_ms)}</td>
                  <td className="px-3 py-2 align-top text-right whitespace-nowrap" onClick={(event): void => { event.stopPropagation(); }}>
                    <div className="inline-flex items-center gap-1">
                      <Button variant="ghost" size="xs" ariaLabel={t('brain.historyFor', { name: row.name })} testId={`brain-row-history-${row.name}`} onClick={(): void => { setSelectedName(row.name); }}>
                        <Icon name="history" aria-hidden="true" />
                        {t('brain.historyShort')}
                      </Button>
                      {row.canUndo ? (
                        <Button variant="outline" size="xs" disabled={busySeq !== null} testId={`brain-row-undo-${row.name}`} onClick={(): void => { void handleUndo(row.name, row.snapshot.seq); }}>
                          <Icon name="rotate-ccw" aria-hidden="true" />
                          {t('brain.undo')}
                        </Button>
                      ) : null}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {selectedName !== null ? (
        <BrainHistoryDrawer
          name={selectedName}
          entries={historyEntries}
          busySeq={busySeq}
          onUndo={(name, seq): void => { void handleUndo(name, seq); }}
          onClose={(): void => { setSelectedName(null); }}
        />
      ) : null}

      <AlertDialog open={clearOpen} onOpenChange={setClearOpen}>
        <AlertDialogContent testId="brain-clear-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('brain.clearTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('brain.clearBody')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <div className="flex flex-col gap-3 px-5 py-4">
            <ToggleGroup value={clearMode} onValueChange={(next): void => { if (next === 'name' || next === 'prefix') setClearMode(next); }} ariaLabel={t('brain.clearMode')} testId="brain-clear-mode">
              <ToggleGroupItem value="name" testId="brain-clear-mode-name">{t('brain.exactName')}</ToggleGroupItem>
              <ToggleGroupItem value="prefix" testId="brain-clear-mode-prefix">{t('brain.prefix')}</ToggleGroupItem>
            </ToggleGroup>
            <Field>
              <FieldLabel htmlFor="brain-clear-scope-input">{t(clearMode === 'name' ? 'brain.exactStateName' : 'brain.statePrefix')}</FieldLabel>
              <Input
                id="brain-clear-scope-input"
                value={clearScopeInput}
                onChange={(event): void => { setClearScopeInput(event.target.value); }}
                placeholder={t(clearMode === 'name' ? 'brain.exampleName' : 'brain.examplePrefix')}
                ariaLabel={t(clearMode === 'name' ? 'brain.exactStateName' : 'brain.statePrefix')}
                testId="brain-clear-scope-input"
              />
              <FieldDescription>
                {t(clearMode === 'name' ? 'brain.removesName' : 'brain.removesPrefix')}
              </FieldDescription>
            </Field>
          </div>
          <AlertDialogFooter>
            <Button variant="outline" size="sm" disabled={clearing} testId="brain-clear-cancel" onClick={(): void => { setClearOpen(false); }}>{t('ui.common.cancel')}</Button>
            <Button variant="destructive" size="sm" disabled={!clearScopeValid || clearing} testId="brain-clear-confirm" onClick={(): void => { void handleConfirmClear(); }}>
              {t(clearMode === 'name' ? 'brain.clearName' : 'brain.clearPrefix')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Panel>
  );
}
