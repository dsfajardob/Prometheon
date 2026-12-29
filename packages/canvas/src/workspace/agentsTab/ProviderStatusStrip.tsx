import type { ReactElement } from 'react';
import type { HarnessId } from '@prometheon/contracts';
import { Button, Icon, part, useI18n } from '@prometheon/ui';
import { ProviderVersionNotices } from '../ProviderVersionNotices';
import { formatProviderVersion } from './agentsTabHelpers';
import type { ProviderStripEntry } from './agentsTabHelpers';

export interface ProviderStatusStripProps {
  readonly entries: readonly ProviderStripEntry[];
  readonly installedCount: number;
  readonly isRefreshing: boolean;
  readonly onOpenHarness?: ((harnessId: HarnessId) => void) | undefined;
  readonly onRefresh: () => void;
}

export function ProviderStatusStrip(props: ProviderStatusStripProps): ReactElement {
  const { entries, installedCount, isRefreshing, onOpenHarness, onRefresh } = props;
  const { t } = useI18n();

  return (
    <>
      <div
        data-testid="detected-providers-strip"
        className="flex flex-wrap items-center gap-x-2 gap-y-1.5 text-xs text-muted-foreground"
      >
        <span className="inline-flex items-center gap-1.5 tabular-nums">
          <Icon name="terminal" className="h-3.5 w-3.5" aria-hidden="true" />
          <span>
            {t('agentsPage.hostClis', { installed: installedCount, total: entries.length })}
          </span>
        </span>
        {entries.map((entry) => {
          const versionText = entry.installed && entry.version !== null ? formatProviderVersion(entry.version) : null;
          const inner = (
            <>
              <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${entry.installed ? 'bg-status-success' : 'bg-status-idle'}`} />
              <span {...(onOpenHarness !== undefined ? { className: 'underline-offset-4 group-hover:underline' } : {})}>{entry.displayName}</span>
              {versionText !== null ? (
                <span className="font-mono text-xs text-muted-foreground">{versionText}</span>
              ) : !entry.installed ? <span>{t('agentsPage.notInstalled')}</span> : null}
            </>
          );
          const base = `inline-flex items-center gap-1.5 rounded-sm px-1.5 py-0.5 text-xs ${entry.installed ? 'text-foreground' : 'text-muted-foreground'}`;
          return onOpenHarness !== undefined ? (
            <button
              key={entry.id}
              {...part('chip')}
              type="button"
              data-testid={`provider-pill-${entry.id}`}
              aria-label={entry.installed ? (versionText !== null ? t('agentsPage.openHarnessVersion', { name: entry.displayName, version: versionText }) : t('agentsPage.openHarness', { name: entry.displayName })) : t('agentsPage.openHarnessMissing', { name: entry.displayName })}
              title={t('agentsPage.open', { name: entry.displayName })}
              onClick={(): void => { onOpenHarness(entry.id); }}
              className={`group cursor-pointer transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${base}`}
            >{inner}</button>
          ) : (
            <span
              key={entry.id}
              data-testid={`provider-pill-${entry.id}`}
              title={entry.installed ? (entry.version !== null ? t('agentsPage.installedVersion', { name: entry.displayName, version: entry.version }) : t('agentsPage.installed', { name: entry.displayName })) : t('agentsPage.notInstalledName', { name: entry.displayName })}
              className={base}
            >{inner}</span>
          );
        })}
        <Button
          variant="ghost"
          size="icon-sm"
          disabled={isRefreshing}
          onClick={onRefresh}
          ariaLabel={t(isRefreshing ? 'agentsPage.refreshing' : 'agentsPage.refresh')}
          title={t('agentsPage.refreshHint')}
          testId="refresh-clis-button"
        >
          <Icon name="refresh-cw"
            className={
              isRefreshing ? 'h-3.5 w-3.5 animate-spin' : 'h-3.5 w-3.5'
            }
            aria-hidden="true"
          />
        </Button>
      </div>
      <ProviderVersionNotices entries={entries} />
    </>
  );
}
