import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { DiagnosticCheckId, DiagnosticCheckItem, DiagnosticSeverity, DiagnosticsReport } from '@prometheon/contracts';
import type { DiagnosticsApiClient } from '@prometheon/domain';
import { ActionMenu, Badge, Button, DropdownMenuItem, PageContainer, PageHeader, SectionHeading } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';

/** Every visible string of the page, in one place for the language catalogs. */
const DIAGNOSTICS_COPY = {
  title: 'Diagnostics',
  description: 'Whether this computer has what Prometheon needs: Git, the CLIs, the port it answers on and its data folder.',
  rerun: 'Re-run checks',
  rerunning: 'Checking…',
  moreActions: 'More diagnostics actions',
  copyJson: 'Copy JSON report',
  copyPath: 'Copy data path',
  copiedJson: 'The report is copied.',
  copiedPath: 'The data path is copied.',
  loading: 'Checking…',
  noDaemon: 'Diagnostics are read from the daemon, which cannot be reached.',
  readFailed: 'The checks could not be read.',
  gitHint: 'Git is checked when Prometheon starts.',
  severity: { ok: 'OK', warning: 'Warning', error: 'Needs a fix' },
  groups: { git: 'Git', harness: 'CLIs', port: 'Ports', data_dir: 'Data folder', server: 'Local server' },
} as const satisfies {
  readonly severity: Readonly<Record<DiagnosticSeverity, string>>;
  readonly groups: Readonly<Record<DiagnosticCheckId, string>>;
  readonly [key: string]: unknown;
};

const TONE: Readonly<Record<DiagnosticSeverity, BadgeTone>> = { ok: 'success', warning: 'warning', error: 'danger' };
const DOT: Readonly<Record<DiagnosticSeverity, string>> = { ok: 'bg-status-success', warning: 'bg-status-warning', error: 'bg-status-error' };

/** The checks grouped by kind, in the order the report first names each kind. */
function groupChecks(checks: readonly DiagnosticCheckItem[]): readonly (readonly [DiagnosticCheckId, readonly DiagnosticCheckItem[]])[] {
  const groups = new Map<DiagnosticCheckId, DiagnosticCheckItem[]>();
  for (const check of checks) groups.set(check.id, [...(groups.get(check.id) ?? []), check]);
  return [...groups.entries()];
}

function CheckRow(props: { readonly check: DiagnosticCheckItem; readonly testId: string }): ReactElement {
  const { check } = props;
  const subject = check.subject ?? null;
  return (
    <li data-testid={props.testId} data-severity={check.severity} className="flex items-start gap-3 px-4 py-3">
      <span aria-hidden="true" className={`mt-1.5 size-2 shrink-0 rounded-full ${DOT[check.severity]}`} />
      <div className="min-w-0 flex-1">
        <p className="text-sm text-foreground tabular-nums">{check.summary}</p>
        {subject !== null && !check.summary.includes(subject) ? (
          <p className="mt-0.5 break-all font-mono text-xs text-muted-foreground tabular-nums">{subject}</p>
        ) : null}
        {check.remediation != null ? <p className="mt-1 text-xs text-muted-foreground">{check.remediation}</p> : null}
      </div>
      <Badge tone={TONE[check.severity]}>{DIAGNOSTICS_COPY.severity[check.severity]}</Badge>
    </li>
  );
}

export interface DiagnosticsPageProps {
  /** `null` without a daemon: nothing is read and no check is shown. */
  readonly client: DiagnosticsApiClient | null;
}

/** Diagnostics: the daemon's prerequisite checks, each with what to do about it. */
export function DiagnosticsPage(props: DiagnosticsPageProps): ReactElement {
  const { client } = props;
  const [report, setReport] = useState<DiagnosticsReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(client !== null);
  const [copied, setCopied] = useState<string | null>(null);
  const asked = useRef(0);

  const read = useCallback((load: (c: DiagnosticsApiClient) => Promise<DiagnosticsReport>): void => {
    if (client === null) return;
    asked.current += 1;
    const mine = asked.current;
    load(client).then(
      (next) => { if (mine === asked.current) { setReport(next); setError(null); setBusy(false); } },
      (err: unknown) => {
        if (mine !== asked.current) return;
        // A failed read shows no checks: never the last report as if it were current.
        setReport(null);
        setError(err instanceof Error && err.message.length > 0 ? err.message : DIAGNOSTICS_COPY.readFailed);
        setBusy(false);
      },
    );
  }, [client]);

  useEffect((): (() => void) => {
    read((c) => c.getDiagnostics());
    return (): void => { asked.current += 1; };
  }, [read]);

  const dataPath = report?.checks.find((c) => c.id === 'data_dir')?.subject ?? null;
  const copy = (text: string, done: string): void => {
    if (navigator.clipboard === undefined) return;
    void navigator.clipboard.writeText(text).then(() => { setCopied(done); }, () => undefined);
  };

  return (
    <div data-testid="page-diagnostics" className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-canvas text-foreground">
      <PageContainer>
        <PageHeader
          title={DIAGNOSTICS_COPY.title}
          description={DIAGNOSTICS_COPY.description}
          meta={report !== null ? <Badge tone={TONE[report.overall]} testId="diagnostics-overall">{DIAGNOSTICS_COPY.severity[report.overall]}</Badge> : undefined}
          actions={(
            <>
              <Button type="button" size="sm" variant="primary" testId="diagnostics-rerun" disabled={client === null || busy} ariaBusy={busy} onClick={(): void => { setBusy(true); setCopied(null); read((c) => c.rerunChecks()); }}>
                {busy ? DIAGNOSTICS_COPY.rerunning : DIAGNOSTICS_COPY.rerun}
              </Button>
              <ActionMenu ariaLabel={DIAGNOSTICS_COPY.moreActions} testId="diagnostics-actions">
                <DropdownMenuItem testId="diagnostics-copy-json" disabled={report === null} onSelect={(): void => { if (report !== null) copy(JSON.stringify(report, null, 2), DIAGNOSTICS_COPY.copiedJson); }}>
                  {DIAGNOSTICS_COPY.copyJson}
                </DropdownMenuItem>
                <DropdownMenuItem testId="diagnostics-copy-path" disabled={dataPath === null} onSelect={(): void => { if (dataPath !== null) copy(dataPath, DIAGNOSTICS_COPY.copiedPath); }}>
                  {DIAGNOSTICS_COPY.copyPath}
                </DropdownMenuItem>
              </ActionMenu>
            </>
          )}
        />
        {copied !== null ? <p role="status" className="-mt-4 text-xs text-muted-foreground">{copied}</p> : null}
        {client === null ? <p className="text-xs text-muted-foreground">{DIAGNOSTICS_COPY.noDaemon}</p> : null}
        {error !== null ? <p role="alert" data-testid="diagnostics-error" className="text-xs text-status-error">{error}</p> : null}
        {client !== null && report === null && error === null ? <p className="text-xs text-muted-foreground">{DIAGNOSTICS_COPY.loading}</p> : null}
        {report !== null ? groupChecks(report.checks).map(([id, checks]) => (
          <section key={id} aria-label={DIAGNOSTICS_COPY.groups[id]} className="flex flex-col gap-3">
            <SectionHeading
              title={DIAGNOSTICS_COPY.groups[id]}
              testId={`diagnostics-group-${id}`}
              count={checks.length > 1 ? checks.length : undefined}
              hint={id === 'git' ? DIAGNOSTICS_COPY.gitHint : undefined}
            />
            <ul className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card">
              {checks.map((check, i) => <CheckRow key={`${check.subject ?? ''}-${String(i)}`} check={check} testId={`diagnostics-check-${id}-${String(i)}`} />)}
            </ul>
          </section>
        )) : null}
      </PageContainer>
    </div>
  );
}
