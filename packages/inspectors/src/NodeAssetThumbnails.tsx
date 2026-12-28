import type { ReactElement } from 'react';
import { isPassiveRasterImageMime } from '@prometheon/contracts';
import type { AssetCatalogId, AssetCatalogRecord, FlowNode, NodeRuntimeState } from '@prometheon/contracts';
import { part, useI18n } from '@prometheon/ui';
import { buildAssetUrl, extractAssetHandles, formatBytes } from './AssetAndDiffPanel';

export interface NodeAssetThumbnailsProps {
  readonly node: FlowNode;
  readonly runtime: NodeRuntimeState | undefined;
  readonly apiBaseUrl: string;
  readonly catalogAssets?: readonly AssetCatalogRecord[] | undefined;
  readonly assetContentUrl?: ((assetId: AssetCatalogId) => string) | undefined;
  readonly promptText?: string | null | undefined;
  readonly onOpenAssets?: (() => void) | undefined;
}

interface Thumb { readonly id: string; readonly src: string; readonly label: string; readonly sizeBytes: number; readonly caption: string | null }

function nodePromptOf(node: FlowNode, promptText: string | null | undefined): string | null {
  for (const raw of [
    promptText,
    node.ui_meta?.turn_tasks?.find((t) => (t.task_prompt?.trim().length ?? 0) > 0)?.task_prompt,
    'Harness' in node.kind ? node.kind.Harness.prompt_template : null,
    'Agent' in node.kind ? node.kind.Agent.overrides?.system_prompt : null,
  ]) {
    const trimmed = raw?.trim() ?? '';
    if (trimmed.length > 0) return trimmed;
  }
  return null;
}

function collectThumbs(props: NodeAssetThumbnailsProps): readonly Thumb[] {
  const { node, runtime, apiBaseUrl, catalogAssets, assetContentUrl, promptText } = props;
  const prompt = nodePromptOf(node, promptText);
  const items: Thumb[] = [];
  const seen = new Set<string>();
  for (const rec of catalogAssets ?? []) {
    if (rec.node_id !== node.id || seen.has(rec.file.hash)) continue;
    const src = isPassiveRasterImageMime(rec.file.mime)
      ? (assetContentUrl?.(rec.id) ?? buildAssetUrl(apiBaseUrl, rec.file.hash))
      : rec.preview_file != null && isPassiveRasterImageMime(rec.preview_file.mime) ? buildAssetUrl(apiBaseUrl, rec.preview_file.hash) : null;
    if (src === null) continue;
    seen.add(rec.file.hash);
    items.push({ id: rec.id, src, label: rec.relative_path, sizeBytes: rec.file.size_bytes, caption: rec.description?.trim() || prompt });
  }
  const handles = [
    ...extractAssetHandles(runtime).filter((e) => e.source !== 'runtime:log').map((e) => e.handle),
    ...('Input' in node.kind && node.kind.Input.value !== 'Skip' && 'Asset' in node.kind.Input.value ? [node.kind.Input.value.Asset] : []),
  ];
  for (const h of handles) {
    if (!isPassiveRasterImageMime(h.mime) || seen.has(h.hash)) continue;
    seen.add(h.hash);
    items.push({ id: h.hash, src: buildAssetUrl(apiBaseUrl, h.hash), label: h.filename, sizeBytes: h.size_bytes, caption: prompt });
  }
  return items;
}

/** Compact passive-image thumbnail strip for `NodeInspectorDrawer` with prompts/descriptions. */
export function NodeAssetThumbnails(props: NodeAssetThumbnailsProps): ReactElement | null {
  const items = collectThumbs(props);
  const { t } = useI18n();
  if (items.length === 0) return null;
  const rowCls = 'flex w-full items-start gap-2 rounded-md border border-border bg-muted/40 p-1.5';
  return (
    <section {...part('panel')} data-testid="node-asset-thumbnails" aria-label={t('assetThumbs.aria')} className="space-y-1.5 rounded-md border border-border bg-card p-2.5">
      <div className="flex items-center justify-between gap-2 text-2xs text-muted-foreground">
        <span className="font-medium text-card-foreground">{t('assetThumbs.title')}</span>
        <span className="tabular-nums">{String(items.length)}</span>
      </div>
      <ul className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        {items.map((item) => {
          const body = (
            <>
              <img {...part('well')} src={item.src} alt={item.label} loading="lazy" className="h-12 w-12 shrink-0 rounded-sm bg-muted object-cover" />
              <div className="min-w-0 flex-1 space-y-0.5 text-left">
                <p className="truncate font-mono text-2xs font-medium text-card-foreground" title={item.label}>{item.label}</p>
                <p className="text-3xs tabular-nums text-muted-foreground">{formatBytes(item.sizeBytes)}</p>
                {item.caption !== null ? <p data-testid={`node-asset-thumb-caption-${item.id}`} className="line-clamp-2 text-2xs text-muted-foreground" title={item.caption}>{item.caption}</p> : null}
              </div>
            </>
          );
          return (
            <li key={item.id} data-testid={`node-asset-thumb-${item.id}`} className="min-w-0">
              {props.onOpenAssets !== undefined ? (
                <button {...part('row')} type="button" onClick={props.onOpenAssets} className={`${rowCls} cursor-pointer transition-colors hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50`}>{body}</button>
              ) : <div {...part('row')} className={rowCls}>{body}</div>}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
