import type { ReactElement } from 'react';
import type { LibraryItemKind, LibraryScannedItem, LibrarySourceRecord, LibrarySupportLevel, LibraryWarningKind } from '@prometheon/contracts';
import { useNavigationStore } from '@prometheon/domain';
import { Badge, Button, DrawerShell, formatNumber, part, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey } from '@prometheon/ui';

export interface LibraryItemDetailDrawerProps {
  readonly item: LibraryScannedItem | null;
  readonly sources: readonly LibrarySourceRecord[];
  readonly onClose: () => void;
}

const SUPPORT_TONE: Record<LibrarySupportLevel, BadgeTone> = { Native: 'success', PromptFallback: 'warning', None: 'neutral' };
const kindKey = (kind: LibraryItemKind): MessageKey => `library.kind.${kind}`;
const warningKey = (kind: LibraryWarningKind): MessageKey => `library.warning.${kind}`;
const supportKey = (level: LibrarySupportLevel): MessageKey => `library.support.${level}`;

function LibraryItemDetailBody(props: Omit<LibraryItemDetailDrawerProps, 'item'> & { readonly item: LibraryScannedItem }): ReactElement {
  const { item, sources, onClose } = props;
  const manifest = item.plugin_manifest ?? null;
  const pinnedCommit = sources.find((s) => s.id === item.source_id)?.pinned_commit ?? null;
  const { locale, t } = useI18n();

  return (
    <DrawerShell title={item.name} subtitle={item.rel_path} testId="library-item-detail-drawer" onClose={onClose}>
      <div className="space-y-4">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <Badge tone={item.kind === 'Plugin' ? 'accent' : 'neutral'}>{t(kindKey(item.kind))}</Badge>
          <span className="text-muted-foreground tabular-nums">{t(item.usage_count === 1 ? 'library.detail.uses.one' : 'library.detail.uses.other', { n: formatNumber(item.usage_count, locale) })}</span>
          {pinnedCommit !== null ? <span className="font-mono text-muted-foreground tabular-nums">{t('library.detail.commit', { sha: pinnedCommit.slice(0, 7) })}</span> : null}
        </div>
        {item.description.length > 0 ? <p className="text-xs leading-relaxed text-muted-foreground">{item.description}</p> : null}
        {item.warnings.length > 0 ? <div className="flex flex-wrap gap-1.5">{item.warnings.map((w) => <Badge key={w} tone="warning">{t(warningKey(w))}</Badge>)}</div> : null}
        {item.env_names.length > 0 ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">{t('library.detail.envNames')}</h3>
            <div className="flex flex-wrap gap-1.5">{item.env_names.map((n) => <Badge key={n} variant="outline" className="font-mono">{n}</Badge>)}</div>
          </section>
        ) : null}
        {item.cli_support.length > 0 ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">{t('library.detail.cliSupport')}</h3>
            <div className="flex flex-wrap gap-1.5">
              {item.cli_support.map((c) => <Badge key={c.harness_id} tone={SUPPORT_TONE[c.level]}>{`${c.harness_id}: ${t(supportKey(c.level))}`}</Badge>)}
            </div>
          </section>
        ) : null}
        {manifest !== null ? (
          // Plugin settings and enablement have one home, so this drawer only points there.
          <section {...part('card')} data-testid="plugin-settings-link" className="flex items-center justify-between gap-3 rounded-lg border border-border bg-card p-3">
            <p className="text-xs text-muted-foreground">{t('library.detail.pluginSettings')}</p>
            <Button variant="secondary" size="xs" testId="plugin-settings-open" onClick={(): void => { useNavigationStore.getState().openSettings('plugins'); }}>
              {t('library.detail.openSettings')}
            </Button>
          </section>
        ) : null}
        {item.content_preview ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">{t('library.detail.preview')}</h3>
            <pre {...part('code')} className="max-h-64 overflow-auto rounded-md border border-border bg-muted p-2.5 font-mono text-xs text-foreground">{item.content_preview}</pre>
          </section>
        ) : null}
      </div>
    </DrawerShell>
  );
}

export function LibraryItemDetailDrawer(props: LibraryItemDetailDrawerProps): ReactElement | null {
  const { item, ...rest } = props;
  if (item === null) return null;
  return <LibraryItemDetailBody key={item.id} item={item} {...rest} />;
}
