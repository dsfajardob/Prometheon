import type { ReactElement } from 'react';
import type { FolderPreflightCategory, FolderPreflightCheck, FolderPreflightReport, FolderPreflightStatus } from '@prometheon/contracts';
import { Badge, Button, ErrorBanner } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { AlertTriangle, CheckCircle2, RefreshCw, X, XCircle } from 'lucide-react';

export interface FolderPreflightPanelProps {
  readonly folderLabel?: string | undefined;
  readonly report: FolderPreflightReport | null;
  readonly loading?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly onRefresh: () => void;
  readonly onClose?: (() => void) | undefined;
}

const PREFLIGHT_CATEGORIES: readonly FolderPreflightCategory[] = ['Layout', 'State', 'Rules', 'Names', 'Place'];
const CATEGORY_HINT: Readonly<Record<FolderPreflightCategory, string>> = {
  Layout: 'Repository structure & checkout',
  State: 'Disk access & Git readiness',
  Rules: 'Hooks, signing & branch rules',
  Names: 'Path characters & length',
  Place: 'Storage & free disk space',
};
const statusTone = (s: FolderPreflightStatus): BadgeTone => (s === 'Pass' ? 'success' : s === 'Warn' ? 'warning' : 'danger');
function StatusIcon({ status }: { readonly status: FolderPreflightStatus }): ReactElement {
  if (status === 'Pass') return <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-success" aria-hidden="true" />;
  if (status === 'Warn') return <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-warning" aria-hidden="true" />;
  return <XCircle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-error" aria-hidden="true" />;
}

export function FolderPreflightPanel(props: FolderPreflightPanelProps): ReactElement {
  const { folderLabel, report, loading = false, errorMessage, onRefresh, onClose } = props;
  const grouped = new Map<FolderPreflightCategory, FolderPreflightCheck[]>(PREFLIGHT_CATEGORIES.map((c) => [c, []]));
  for (const check of report?.checks ?? []) grouped.get(check.category)?.push(check);
  const countBy = (st: FolderPreflightStatus): number => report?.checks.filter((c) => c.status === st).length ?? 0;

  return (
    <div data-testid="folder-preflight-panel" className="mt-3 rounded-lg border border-border bg-card p-3.5 text-card-foreground">
      <div className="flex flex-wrap items-start justify-between gap-2 border-b border-border pb-2.5">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <h4 className="text-xs font-semibold text-foreground">Can agents work here?</h4>
            {folderLabel !== undefined && folderLabel.length > 0 ? <span className="text-xs text-muted-foreground">· {folderLabel}</span> : null}
            {report !== null ? <Badge tone={statusTone(report.overall_status)} testId="preflight-overall-status">{report.overall_status}</Badge> : null}
          </div>
          {report !== null ? (
            <div className="flex flex-wrap items-center gap-3 text-[11px] text-muted-foreground">
              <span className="font-mono break-all">{report.path}</span>
              <span className="tabular-nums" data-testid="preflight-counts">{String(countBy('Pass'))} passed · {String(countBy('Warn'))} warnings · {String(countBy('Fail'))} failed</span>
            </div>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <Button type="button" variant="secondary" size="xs" disabled={loading} testId="preflight-refresh-button" onClick={onRefresh}>
            <RefreshCw className={`h-3 w-3 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" /><span>{loading ? 'Checking...' : 'Refresh'}</span>
          </Button>
          {onClose !== undefined ? <Button type="button" variant="ghost" size="icon-sm" ariaLabel="Close preflight report" testId="preflight-close-button" onClick={onClose}><X className="h-3.5 w-3.5" aria-hidden="true" /></Button> : null}
        </div>
      </div>
      {errorMessage !== undefined && errorMessage !== null && errorMessage.trim().length > 0 ? <div className="mt-2.5"><ErrorBanner title="Preflight Check Failed" messages={[errorMessage]} testId="preflight-error-banner" /></div> : null}
      {loading && report === null ? <p className="py-4 text-xs text-muted-foreground" data-testid="preflight-loading">Checking folder readiness...</p> : report === null ? <p className="py-4 text-xs text-muted-foreground">Run a check to verify whether agents can safely work in this folder.</p> : (
        <div className="mt-3 grid grid-cols-1 gap-2.5 md:grid-cols-2">
          {PREFLIGHT_CATEGORIES.map((category) => {
            const items = grouped.get(category) ?? [];
            return (
              <div key={category} data-testid={`preflight-category-${category}`} className="rounded-md border border-border bg-muted/40 p-2.5">
                <div className="mb-2 flex items-center justify-between gap-2">
                  <div><h5 className="text-xs font-semibold text-foreground">{category}</h5><p className="text-[11px] text-muted-foreground">{CATEGORY_HINT[category]}</p></div>
                  <span className="tabular-nums text-[11px] font-medium text-muted-foreground">{String(items.length)}</span>
                </div>
                {items.length === 0 ? <p className="text-[11px] text-muted-foreground">No checks reported.</p> : (
                  <ul className="space-y-2">
                    {items.map((check) => (
                      <li key={check.id} data-testid={`preflight-check-${check.id}`} className="flex items-start gap-2 text-xs">
                        <StatusIcon status={check.status} />
                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="flex flex-wrap items-center gap-1.5"><Badge tone={statusTone(check.status)} testId={`preflight-check-status-${check.id}`}>{check.status}</Badge><span className="text-xs text-foreground">{check.summary}</span></div>
                          {check.remediation !== undefined && check.remediation !== null && check.remediation.trim().length > 0 ? <p className="text-[11px] text-muted-foreground">{check.remediation}</p> : null}
                        </div>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
