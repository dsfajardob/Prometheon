import { createContext, useContext, useEffect, useState } from 'react';
import type { Context, ReactElement } from 'react';
import type { DashboardQueryParams, DashboardResponse, DashboardRow, RecentConsumptionSummary } from '@prometheon/contracts';
import { consumptionQuery, readDashboardState, tokensShownParts, useNavigationStore, writeDashboardState } from '@prometheon/domain';
import type { DashboardApiClient } from '@prometheon/domain';
import { Button, SectionHeading, StatTile, formatNumber, translate, useI18n } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { BigNumbers, Disclosures } from './DashboardChartsAndKpis';
import { figureText, moneyFiguresIn } from './consumptionWords';

/** The consumption Dashboard's client, given by the workbench; `null` without a daemon. */
export const DashboardClientContext: Context<DashboardApiClient | null> = createContext<DashboardApiClient | null>(null);

/** Opens the Dashboard at `params`: the place goes into the page's address, which the page reads. */
export function openDashboard(params: DashboardQueryParams): void {
  writeDashboardState(params);
  const nav = useNavigationStore.getState();
  nav.closeSession();
  nav.setActivePage('dashboard');
}

/** A quiet link to the Dashboard at `params`. */
export function OpenDashboardButton(props: { readonly params: DashboardQueryParams; readonly label?: string; readonly testId?: string }): ReactElement {
  const { t } = useI18n();
  return (
    <Button size="sm" variant="ghost" testId={props.testId} onClick={() => { openDashboard(props.params); }}>
      {props.label ?? t('dashboard.open')}
    </Button>
  );
}

type RecentScope = { readonly project_id?: string; readonly folder_id?: string };

/** The last 30 days of a scope (all projects, a project or a folder) from `GET /api/dashboard/recent`; `null` until read. */
export function useRecentConsumption(scope: RecentScope, changedAt = 0): RecentConsumptionSummary | null {
  const client = useContext(DashboardClientContext);
  const [read, setRead] = useState<{ readonly key: string; readonly summary: RecentConsumptionSummary } | null>(null);
  const key = `${scope.project_id ?? ''}|${scope.folder_id ?? ''}`;
  // Read again when `changedAt` moves; the last figures stay on screen meanwhile.
  const readKey = `${key}|${String(changedAt)}`;
  useEffect(() => {
    if (client === null) return undefined;
    let live = true;
    const [projectId, folderId] = readKey.split('|');
    client.recent({ days: 30, ...(projectId ? { project_id: projectId } : {}), ...(folderId ? { folder_id: folderId } : {}) }).then(
      (summary) => { if (live) setRead({ key: `${projectId ?? ''}|${folderId ?? ''}`, summary }); },
      () => { /* Nothing is shown rather than made up. */ },
    );
    return () => { live = false; };
  }, [client, readKey]);
  return read?.key === key ? read.summary : null;
}

/** Billed and API-equivalent dollars of the last 30 days, as two tiles: never added together, "not priced" rather than $0. */
export function RecentMoneyTiles(props: { readonly summary: RecentConsumptionSummary }): ReactElement {
  const { locale, t } = useI18n();
  const shown = moneyFiguresIn(props.summary.money, props.summary.runs, locale);
  const notes = shown.notes.length === 0 ? undefined : shown.notes.join(' · ');
  return (
    <>
      <StatTile label={t('dashboard.col.billed')} value={shown.billed} valueTestId="recent-billed" hint={t('dashboard.billedHint')} />
      <StatTile label={t('dashboard.col.apiEquivalent')} value={shown.apiEquivalent} valueTestId="recent-api-equivalent"
        hint={notes ?? t('dashboard.apiEquivalentHint')} />
    </>
  );
}

/** One Dashboard read at `params` (keyed by its query text), `null` until read or without a daemon. */
export function useDashboardRead(params: DashboardQueryParams): DashboardResponse | null {
  const client = useContext(DashboardClientContext);
  const key = consumptionQuery(params);
  const [read, setRead] = useState<{ readonly key: string; readonly response: DashboardResponse } | null>(null);
  useEffect(() => {
    if (client === null) return undefined;
    let live = true;
    client.dashboard(readDashboardState(key)).then(
      (response) => { if (live) setRead({ key, response }); },
      () => { /* Nothing is shown rather than made up. */ },
    );
    return () => { live = false; };
  }, [client, key]);
  return read?.key === key ? read.response : null;
}

/** Home's last 30 days from the daemon: Billed and API-equivalent apart, and the runs counted. */
export function HomeRecentConsumption(props: { readonly changedAt: number }): ReactElement | null {
  const recent = useRecentConsumption({}, props.changedAt);
  const { locale, t } = useI18n();
  if (recent === null) return null;
  return (
    <div data-testid="home-recent-consumption" className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
      <RecentMoneyTiles summary={recent} />
      <StatTile label={t('dashboard.col.runs')} value={formatNumber(recent.runs, locale)} valueTestId="recent-runs" hint={t(recent.sessions === 1 ? 'deleteImpact.count.session.one' : 'deleteImpact.count.session.other', { n: formatNumber(recent.sessions, locale) })} />
    </div>
  );
}

/** A project's last 30 days as the Dashboard's big numbers, above its own tiles. */
export function ProjectConsumptionNumbers(props: { readonly projectId: string }): ReactElement | null {
  const params: DashboardQueryParams = { level: 'project', project_id: props.projectId };
  const response = useDashboardRead(params);
  const { t } = useI18n();
  if (response === null) return null;
  return (
    <section className="space-y-2" data-testid="project-consumption" aria-label={t('dashboard.projectLast30')}>
      <SectionHeading title={t('dashboard.preset.last30')} actions={<OpenDashboardButton params={params} testId="project-open-dashboard" />} />
      <BigNumbers response={response} />
      <Disclosures omitted={response.omitted} />
    </section>
  );
}

/** Each folder's row of its project's last 30 days, by folder id. */
export function useFolderUsage(projectId: string): ReadonlyMap<string, DashboardRow> | null {
  const response = useDashboardRead({ level: 'project', project_id: projectId });
  if (response === null) return null;
  return new Map(response.rows.filter((r) => r.kind === 'folder').map((r) => [r.key, r]));
}


/** A folder's last 30 days as one sentence: its tokens ("tokens not reported" when none were), billed and API-equivalent. */
function folderLine(row: DashboardRow, locale: Locale): string {
  const money = moneyFiguresIn(row.money, row.runs, locale);
  const tokens = tokensShownParts(row.input_tokens + row.output_tokens, row.runs, row.tokens_not_reported);
  const tokenPhrase = tokens.kind === 'not_reported'
    ? translate(locale, 'consumption.tokensNotReported')
    : translate(locale, 'consumption.tokens', { value: figureText(tokens, locale, (n) => formatNumber(n, locale)) });
  return translate(locale, 'consumption.folderLine', { tokens: tokenPhrase, billed: money.billed, api: money.apiEquivalent });
}

/** A folder's last 30 days on one line, with its Dashboard link. Card work only: a session's other runs are Shared work. */
export function FolderUsageLine(props: { readonly projectId: string; readonly folderId: string; readonly row: DashboardRow | undefined }): ReactElement {
  const { row } = props;
  const { locale, t } = useI18n();
  const text = row === undefined ? t('dashboard.folderNoWork') : folderLine(row, locale);
  return (
    <div className="flex items-center gap-2 text-[11px] tabular-nums text-muted-foreground" data-testid={`folder-usage-${props.folderId}`}>
      <span title={t('dashboard.folderTitle')}>{text}</span>
      <OpenDashboardButton label={t('workspacePages.dashboard')} params={{ level: 'folder', project_id: props.projectId, folder_id: props.folderId }} testId={`folder-open-dashboard-${props.folderId}`} />
    </div>
  );
}
