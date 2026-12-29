import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  DiagnosticCheckId,
  DiagnosticCheckItem,
  DiagnosticLanguagePackEntry,
  DiagnosticPluginEntry,
  DiagnosticSeverity,
  DiagnosticsExtensions,
  DiagnosticsReport,
  ExtensionCompatibility,
  LibrarySourceKind,
  PluginState,
} from '@prometheon/contracts';
import type { DiagnosticsApiClient } from '@prometheon/domain';
import { ActionMenu, Badge, Button, DropdownMenuItem, PageContainer, PageHeader, SectionHeading, getLocale, part, toast, translate, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey, UseI18nResult } from '@prometheon/ui';

type T = UseI18nResult['t'];

/** The page's words, as catalog keys; the checks' own sentences are the daemon's. */
const SEVERITY: Readonly<Record<DiagnosticSeverity, MessageKey>> = {
  ok: 'diagnostics.severity.ok', warning: 'diagnostics.severity.warning', error: 'diagnostics.severity.error',
};
const GROUPS: Readonly<Record<DiagnosticCheckId, MessageKey>> = {
  git: 'diagnostics.group.git', harness: 'diagnostics.group.harness', port: 'diagnostics.group.port', data_dir: 'diagnostics.group.data_dir', server: 'diagnostics.group.server',
};
const PLUGIN_STATE_LABEL: Readonly<Record<PluginState, MessageKey>> = {
  on: 'diagnostics.extensions.pluginState.on',
  off: 'diagnostics.extensions.pluginState.off',
  needs_approval: 'diagnostics.extensions.pluginState.needs_approval',
  incompatible: 'diagnostics.extensions.pluginState.incompatible',
};
const PLUGIN_STATE_TONE: Readonly<Record<PluginState, BadgeTone>> = {
  on: 'success', off: 'neutral', needs_approval: 'warning', incompatible: 'danger',
};
const SOURCE_KIND_LABEL: Readonly<Record<LibrarySourceKind, MessageKey>> = {
  LocalFolder: 'diagnostics.extensions.source.LocalFolder',
  GitHub: 'diagnostics.extensions.source.GitHub',
  BuiltinPlugin: 'diagnostics.extensions.source.BuiltinPlugin',
  LocalMcp: 'diagnostics.extensions.source.LocalMcp',
};

const TONE: Readonly<Record<DiagnosticSeverity, BadgeTone>> = { ok: 'success', warning: 'warning', error: 'danger' };
const DOT: Readonly<Record<DiagnosticSeverity, string>> = { ok: 'bg-status-success', warning: 'bg-status-warning', error: 'bg-status-error' };

function compatibilityLabel(compat: ExtensionCompatibility, t: T): string {
  switch (compat.status) {
    case 'compatible': return t('diagnostics.extensions.compat.compatible');
    case 'outdated': return t('diagnostics.extensions.compat.outdated', { max: compat.max });
    case 'needs_newer_core': return t('diagnostics.extensions.compat.needsNewerCore', { min: compat.min });
    case 'unsupported_schema_version': return t('diagnostics.extensions.compat.unsupported', { version: compat.schema_version });
    default: return compat satisfies never;
  }
}

function compatibilityTone(compat: ExtensionCompatibility): BadgeTone | null {
  switch (compat.status) {
    case 'compatible': return null;
    case 'outdated': return 'warning';
    case 'needs_newer_core':
    case 'unsupported_schema_version': return 'danger';
    default: return compat satisfies never;
  }
}

function PluginExtensionRow(props: { readonly plugin: DiagnosticPluginEntry }): ReactElement {
  const { plugin } = props;
  const { t } = useI18n();
  const author = plugin.author != null && plugin.author.trim().length > 0 ? plugin.author : t('diagnostics.extensions.noAuthor');
  const ownGrantProjects = plugin.projects_with_own_grants ?? 0;
  const scopeParts: string[] = [
    author,
    t(SOURCE_KIND_LABEL[plugin.source]),
    t(plugin.app_enabled ? 'diagnostics.extensions.appOn' : 'diagnostics.extensions.appOff'),
  ];
  if (plugin.projects_enabled === 1) scopeParts.push(t('diagnostics.extensions.projectsEnabledOne'));
  else if (plugin.projects_enabled > 1) scopeParts.push(t('diagnostics.extensions.projectsEnabledMany', { count: plugin.projects_enabled }));

  const grantParts: string[] = [];
  if (plugin.requested_grants.length > 0) {
    grantParts.push(t('diagnostics.extensions.requestedGrants', { grants: plugin.requested_grants.join(', ') }));
    const grantedText = plugin.granted.length > 0 ? plugin.granted.join(', ') : t('diagnostics.extensions.none');
    grantParts.push(t('diagnostics.extensions.granted', { grants: grantedText }));
  }
  if (ownGrantProjects === 1) grantParts.push(t('diagnostics.extensions.projectsWithGrantsOne'));
  else if (ownGrantProjects > 1) grantParts.push(t('diagnostics.extensions.projectsWithGrantsMany', { count: ownGrantProjects }));

  return (
    <li data-testid={`diagnostics-plugin-${plugin.plugin_id}`} className="flex items-start justify-between gap-3 px-4 py-3">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline gap-2">
          <span className="text-sm font-medium text-foreground">{plugin.name}</span>
          <span className="font-mono text-xs text-muted-foreground">{plugin.plugin_id}</span>
          <span className="font-mono text-xs text-muted-foreground tabular-nums">{plugin.version}</span>
        </div>
        <p className="mt-0.5 text-xs text-muted-foreground tabular-nums">{scopeParts.join(' · ')}</p>
        {grantParts.length > 0 ? (
          <p className="mt-1 font-mono text-xs text-muted-foreground tabular-nums">{grantParts.join(' · ')}</p>
        ) : null}
      </div>
      <Badge tone={PLUGIN_STATE_TONE[plugin.state]}>{t(PLUGIN_STATE_LABEL[plugin.state])}</Badge>
    </li>
  );
}

function LanguagePackExtensionRow(props: { readonly pack: DiagnosticLanguagePackEntry }): ReactElement {
  const { pack } = props;
  const { t } = useI18n();
  const author = pack.author.trim().length > 0 ? pack.author : t('diagnostics.extensions.noAuthor');
  const compatText = compatibilityLabel(pack.compatibility, t);
  const compatBadgeTone = compatibilityTone(pack.compatibility);
  const details = [
    author,
    t('diagnostics.extensions.translated', { translated: pack.translated, total: pack.english_keys }),
    compatText,
  ].join(' · ');

  return (
    <li data-testid={`diagnostics-language-${pack.language}`} className="flex items-start justify-between gap-3 px-4 py-3">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline gap-2">
          <span className="text-sm font-medium text-foreground">{pack.name}</span>
          <span className="font-mono text-xs text-muted-foreground">{pack.language}</span>
          {pack.version.length > 0 ? <span className="font-mono text-xs text-muted-foreground tabular-nums">{pack.version}</span> : null}
        </div>
        <p className="mt-0.5 text-xs text-muted-foreground tabular-nums">{details}</p>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {pack.active ? <Badge tone="info">{t('diagnostics.extensions.active')}</Badge> : null}
        {compatBadgeTone !== null ? <Badge tone={compatBadgeTone}>{compatText}</Badge> : null}
      </div>
    </li>
  );
}

function ExtensionsSections(props: { readonly extensions: DiagnosticsExtensions }): ReactElement {
  const { extensions } = props;
  const { t } = useI18n();
  return (
    <>
      <section aria-label={t('diagnostics.extensions.plugins')} className="flex flex-col gap-3">
        <SectionHeading
          title={t('diagnostics.extensions.plugins')}
          testId="diagnostics-group-plugins"
          count={extensions.plugins.length > 0 ? extensions.plugins.length : undefined}
          hint={t('diagnostics.extensions.pluginsHint')}
        />
        {extensions.plugins.length === 0 ? (
          <p data-testid="diagnostics-plugins-empty" className="text-xs text-muted-foreground">{t('diagnostics.extensions.noPlugins')}</p>
        ) : (
          <ul {...part('card')} className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card">
            {extensions.plugins.map((plugin) => <PluginExtensionRow key={plugin.plugin_id} plugin={plugin} />)}
          </ul>
        )}
      </section>
      <section aria-label={t('diagnostics.extensions.languagePacks')} className="flex flex-col gap-3">
        <SectionHeading
          title={t('diagnostics.extensions.languagePacks')}
          testId="diagnostics-group-language-packs"
          count={extensions.language_packs.length > 0 ? extensions.language_packs.length : undefined}
          hint={t('diagnostics.extensions.languagePacksHint')}
        />
        {extensions.language_packs.length === 0 ? (
          <p data-testid="diagnostics-languages-empty" className="text-xs text-muted-foreground">{t('diagnostics.extensions.noLanguagePacks')}</p>
        ) : (
          <ul {...part('card')} className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card">
            {extensions.language_packs.map((pack) => <LanguagePackExtensionRow key={pack.language} pack={pack} />)}
          </ul>
        )}
      </section>
    </>
  );
}

/** The checks grouped by kind, in the order the report first names each kind. */
function groupChecks(checks: readonly DiagnosticCheckItem[]): readonly (readonly [DiagnosticCheckId, readonly DiagnosticCheckItem[]])[] {
  const groups = new Map<DiagnosticCheckId, DiagnosticCheckItem[]>();
  for (const check of checks) groups.set(check.id, [...(groups.get(check.id) ?? []), check]);
  return [...groups.entries()];
}

function CheckRow(props: { readonly check: DiagnosticCheckItem; readonly testId: string }): ReactElement {
  const { check } = props;
  const { t } = useI18n();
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
      {/* One mark per row: the dot says OK; a row that needs something also says so in words. */}
      {check.severity !== 'ok' ? <Badge tone={TONE[check.severity]}>{t(SEVERITY[check.severity])}</Badge> : null}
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
  const asked = useRef(0);
  const { t } = useI18n();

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
        setError(err instanceof Error && err.message.length > 0 ? err.message : translate(getLocale(), 'diagnostics.readFailed'));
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
    void navigator.clipboard.writeText(text).then(() => { toast.success(done); }, () => undefined);
  };

  return (
    <div data-testid="page-diagnostics" className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-canvas text-foreground">
      <PageContainer>
        <PageHeader
          title={t('shell.page.diagnostics')}
          description={t('diagnostics.description')}
          meta={report !== null ? <Badge tone={TONE[report.overall]} testId="diagnostics-overall">{t(SEVERITY[report.overall])}</Badge> : undefined}
          actions={(
            <>
              <Button type="button" size="sm" variant="primary" testId="diagnostics-rerun" disabled={client === null || busy} ariaBusy={busy} onClick={(): void => { setBusy(true); read((c) => c.rerunChecks()); }}>
                {busy ? t('diagnostics.checking') : t('diagnostics.rerun')}
              </Button>
              <ActionMenu ariaLabel={t('diagnostics.moreActions')} testId="diagnostics-actions">
                <DropdownMenuItem testId="diagnostics-copy-json" disabled={report === null} onSelect={(): void => { if (report !== null) copy(JSON.stringify(report, null, 2), t('diagnostics.copiedJson')); }}>
                  {t('diagnostics.copyJson')}
                </DropdownMenuItem>
                <DropdownMenuItem testId="diagnostics-copy-path" disabled={dataPath === null} onSelect={(): void => { if (dataPath !== null) copy(dataPath, t('diagnostics.copiedPath')); }}>
                  {t('diagnostics.copyPath')}
                </DropdownMenuItem>
              </ActionMenu>
            </>
          )}
        />
        {client === null ? <p className="text-xs text-muted-foreground">{t('diagnostics.noDaemon')}</p> : null}
        {error !== null ? <p role="alert" data-testid="diagnostics-error" className="text-xs text-status-error">{error}</p> : null}
        {client !== null && report === null && error === null ? <p className="text-xs text-muted-foreground">{t('diagnostics.checking')}</p> : null}
        {report !== null ? groupChecks(report.checks).map(([id, checks]) => (
          <section key={id} aria-label={t(GROUPS[id])} className="flex flex-col gap-3">
            <SectionHeading
              title={t(GROUPS[id])}
              testId={`diagnostics-group-${id}`}
              count={checks.length > 1 ? checks.length : undefined}
              hint={id === 'git' ? t('diagnostics.gitHint') : undefined}
            />
            <ul {...part('card')} className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card">
              {checks.map((check, i) => <CheckRow key={`${check.subject ?? ''}-${String(i)}`} check={check} testId={`diagnostics-check-${id}-${String(i)}`} />)}
            </ul>
          </section>
        )) : null}
        {report?.extensions != null ? <ExtensionsSections extensions={report.extensions} /> : null}
      </PageContainer>
    </div>
  );
}
