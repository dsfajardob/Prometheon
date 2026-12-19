import type { ReactElement } from 'react';
import type { LibraryScannedItem, LibrarySourceRecord, LibrarySupportLevel } from '@prometheon/contracts';
import { useNavigationStore } from '@prometheon/domain';
import { Badge, Button, DrawerShell } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';

export interface LibraryItemDetailDrawerProps {
  readonly item: LibraryScannedItem | null;
  readonly sources: readonly LibrarySourceRecord[];
  readonly onClose: () => void;
}

const SUPPORT_TONE: Record<LibrarySupportLevel, BadgeTone> = { Native: 'success', PromptFallback: 'warning', None: 'neutral' };

function LibraryItemDetailBody(props: Omit<LibraryItemDetailDrawerProps, 'item'> & { readonly item: LibraryScannedItem }): ReactElement {
  const { item, sources, onClose } = props;
  const manifest = item.plugin_manifest ?? null;
  const pinnedCommit = sources.find((s) => s.id === item.source_id)?.pinned_commit ?? null;

  return (
    <DrawerShell title={item.name} subtitle={item.rel_path} testId="library-item-detail-drawer" onClose={onClose}>
      <div className="space-y-4">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <Badge tone={item.kind === 'Plugin' ? 'accent' : 'neutral'}>{item.kind}</Badge>
          <span className="text-muted-foreground tabular-nums">{`${String(item.usage_count)} uses`}</span>
          {pinnedCommit !== null ? <span className="font-mono text-muted-foreground tabular-nums">{`commit ${pinnedCommit.slice(0, 7)}`}</span> : null}
        </div>
        {item.description.length > 0 ? <p className="text-xs leading-relaxed text-muted-foreground">{item.description}</p> : null}
        {item.warnings.length > 0 ? <div className="flex flex-wrap gap-1.5">{item.warnings.map((w) => <Badge key={w} tone="warning">{w}</Badge>)}</div> : null}
        {item.env_names.length > 0 ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">Required environment variables</h3>
            <div className="flex flex-wrap gap-1.5">{item.env_names.map((n) => <Badge key={n} variant="outline" className="font-mono">{n}</Badge>)}</div>
          </section>
        ) : null}
        {item.cli_support.length > 0 ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">CLI support</h3>
            <div className="flex flex-wrap gap-1.5">
              {item.cli_support.map((c) => <Badge key={c.harness_id} tone={SUPPORT_TONE[c.level]}>{`${c.harness_id}: ${c.level}`}</Badge>)}
            </div>
          </section>
        ) : null}
        {manifest !== null ? (
          // Plugin settings and enablement have one home, so this drawer only points there.
          <section data-testid="plugin-settings-link" className="flex items-center justify-between gap-3 rounded-lg border border-border bg-card p-3">
            <p className="text-xs text-muted-foreground">Plugin settings are in Settings → Plugins and in each project's settings.</p>
            <Button variant="secondary" size="xs" testId="plugin-settings-open" onClick={(): void => { useNavigationStore.getState().openSettings('plugins'); }}>
              Open Settings
            </Button>
          </section>
        ) : null}
        {item.content_preview ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">Preview</h3>
            <pre className="max-h-64 overflow-auto rounded-md border border-border bg-muted p-2.5 font-mono text-xs text-foreground">{item.content_preview}</pre>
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
