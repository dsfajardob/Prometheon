import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { DiffFileStatus, ProjectSpecVersion, SpecDiffLineKind, SpecId, SpecVersionDiff } from '@prometheon/contracts';
import { Badge, Button, ErrorBanner, Icon, NativeSelect, part, useI18n } from '@prometheon/ui';
import type { BadgeTone, NativeSelectOption } from '@prometheon/ui';

export interface SpecDiffPanelProps {
  readonly specId: SpecId;
  readonly versions: readonly ProjectSpecVersion[];
  readonly currentVersion: number;
  readonly diff: SpecVersionDiff | null;
  readonly loading?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly onLoadDiff: (specId: SpecId, verA: number, verB: number) => Promise<SpecVersionDiff | null> | void;
}

const FILE_TONE: Readonly<Record<DiffFileStatus, BadgeTone>> = { added: 'success', modified: 'info', deleted: 'danger', renamed: 'warning' };
const LINE_CLASS: Readonly<Record<SpecDiffLineKind, string>> = { added: 'bg-status-success/10 text-status-success', removed: 'bg-status-error/10 text-status-error', context: 'text-muted-foreground' };

export function SpecDiffPanel(props: SpecDiffPanelProps): ReactElement {
  const { specId, versions, currentVersion, diff, loading = false, errorMessage, onLoadDiff } = props;
  const { t } = useI18n();
  const sorted = useMemo(() => [...versions].sort((a, b) => b.version - a.version), [versions]);
  const scopeKey = `${specId}:${String(versions.length)}:${String(currentVersion)}`;
  const [sel, setSel] = useState<{ readonly key: string; readonly from: number; readonly to: number } | null>(null);
  const fromVersion = sel !== null && sel.key === scopeKey ? sel.from : (sorted[1]?.version ?? sorted[0]?.version ?? currentVersion);
  const toVersion = sel !== null && sel.key === scopeKey ? sel.to : (sorted[0]?.version ?? currentVersion);

  const lastLoadedRef = useRef<string | null>(null);
  useEffect(() => {
    const k = `${specId}:${String(fromVersion)}:${String(toVersion)}`;
    if (sorted.length >= 2 && lastLoadedRef.current !== k) { lastLoadedRef.current = k; void onLoadDiff(specId, fromVersion, toVersion); }
  }, [specId, fromVersion, toVersion, sorted.length, onLoadDiff]);

  const opts = useMemo<readonly NativeSelectOption[]>(() => sorted.map((v) => ({ value: String(v.version), label: `v${String(v.version)} · ${v.author_label}` })), [sorted]);

  return (
    <div data-testid="spec-diff-panel" className="space-y-3">
      <div {...part('well')} className="flex flex-wrap items-end gap-3 rounded-md border border-border bg-muted/40 p-3">
        <div className="min-w-36 flex-1"><NativeSelect id="spec-diff-from" label={t('specDiff.from')} value={String(fromVersion)} options={opts} disabled={loading || opts.length === 0} testId="spec-diff-from-select" onChange={(v): void => { const n = Number.parseInt(v, 10); if (Number.isInteger(n)) setSel({ key: scopeKey, from: n, to: toVersion }); }} /></div>
        <div className="min-w-36 flex-1"><NativeSelect id="spec-diff-to" label={t('specDiff.to')} value={String(toVersion)} options={opts} disabled={loading || opts.length === 0} testId="spec-diff-to-select" onChange={(v): void => { const n = Number.parseInt(v, 10); if (Number.isInteger(n)) setSel({ key: scopeKey, from: fromVersion, to: n }); }} /></div>
        <Button type="button" variant="secondary" size="sm" disabled={loading || sorted.length === 0} testId="spec-diff-compare-button" onClick={(): void => { lastLoadedRef.current = `${specId}:${String(fromVersion)}:${String(toVersion)}`; void onLoadDiff(specId, fromVersion, toVersion); }}>
          <Icon name="git-compare" className="h-3.5 w-3.5" aria-hidden="true" /><span>{loading ? t('specDiff.comparing') : t('assetDetail.compare')}</span>
        </Button>
      </div>
      {errorMessage != null && errorMessage.trim().length > 0 ? <ErrorBanner title={t('specDiff.error')} messages={[errorMessage]} testId="spec-diff-error" /> : null}
      {sorted.length < 2 && diff === null ? <p data-testid="spec-diff-empty" className="py-3 text-xs text-muted-foreground">{t('specDiff.needTwo')}</p>
        : loading && diff === null ? <p data-testid="spec-diff-loading" className="py-3 text-xs text-muted-foreground">{t('specDiff.loading')}</p>
        : diff !== null ? (
          <div className="space-y-3" data-testid="spec-diff-result">
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs tabular-nums text-muted-foreground">
              <span>{t('specDiff.range', { from: diff.from_version, to: diff.to_version, n: diff.documents.length })}</span>
              <div className="flex items-center gap-2"><span className="text-status-success">{`+${String(diff.total_added_lines)}`}</span><span className="text-status-error">{`-${String(diff.total_removed_lines)}`}</span></div>
            </div>
            {diff.documents.length === 0 ? <p className="py-2 text-xs text-muted-foreground">{t('specDiff.none')}</p> : diff.documents.map((doc) => (
              <div key={doc.path} {...part('card')} data-testid={`spec-diff-doc-${doc.path}`} className="overflow-hidden rounded-md border border-border bg-card">
                <div {...part('card-header')} className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/40 px-3 py-2 text-xs">
                  <div className="flex items-center gap-2"><span className="font-mono font-medium text-foreground">{doc.path}</span><Badge tone={FILE_TONE[doc.status]}>{doc.status}</Badge></div>
                  <span className="tabular-nums text-2xs"><span className="text-status-success">{`+${String(doc.added_lines)}`}</span>{' '}<span className="text-status-error">{`-${String(doc.removed_lines)}`}</span></span>
                </div>
                <div className="max-h-72 overflow-auto font-mono text-2xs leading-5">
                  {doc.lines.map((l, idx) => (
                    <div key={`${doc.path}-${String(idx)}`} className={`flex gap-2 px-3 py-0.5 ${LINE_CLASS[l.kind]}`}>
                      <span className="w-8 shrink-0 select-none text-right tabular-nums text-muted-foreground">{l.old_line != null ? String(l.old_line) : ''}</span>
                      <span className="w-8 shrink-0 select-none text-right tabular-nums text-muted-foreground">{l.new_line != null ? String(l.new_line) : ''}</span>
                      <span className="w-3 shrink-0 select-none">{l.kind === 'added' ? '+' : l.kind === 'removed' ? '-' : ' '}</span>
                      <span className="whitespace-pre-wrap break-all">{l.text}</span>
                    </div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        ) : null}
    </div>
  );
}
