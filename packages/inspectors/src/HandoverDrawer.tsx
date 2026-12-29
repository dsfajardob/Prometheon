import type { ReactElement, ReactNode } from 'react';
import { isPassiveRasterImageMime } from '@prometheon/contracts';
import type {
  AgentAttribution, AssetCatalogId, AssetCatalogRecord, AssetMeasures, ChildHandoverStatus, HandoverAssetItem, HandoverRecord, Value,
} from '@prometheon/contracts';
import { Badge, Button, DrawerShell, SectionHeading, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey, MessageParams } from '@prometheon/ui';
import { buildAssetUrl, formatBytes } from './AssetAndDiffPanel';

export interface HandoverDrawerProps {
  /** What the child session handed back to the flow step that started it. */
  readonly handover: HandoverRecord;
  /** The name of the flow the child ran, for the header; its id shows only when no name is known. */
  readonly flowName?: string | undefined;
  /** The daemon's address (empty on the same origin): pictures and downloads come from `/api/assets/{hash}`. */
  readonly apiBaseUrl: string;
  /** How many passes the step's loop allows; given only when the step stands in a loop. */
  readonly loopPassLimit?: number | undefined;
  /** Optional collected asset records from the child session tree for enriching thumbnails and measures. */
  readonly catalogAssets?: readonly AssetCatalogRecord[] | undefined;
  /** Optional session asset content URL resolver for catalog assets. */
  readonly assetContentUrl?: ((assetId: AssetCatalogId) => string) | undefined;
  /** Optional prompt captions keyed by catalog asset id or file hash. */
  readonly assetPrompts?: Readonly<Record<string, string>> | undefined;
  /** "Write it as text": the parent's orchestrator writes the note as prose. Without it the action is not shown. */
  readonly onWriteAsText?: (() => void) | undefined;
  /** True while that text is being written. */
  readonly writingText?: boolean | undefined;
  readonly onClose: () => void;
}

const MAX_HANDOVER_THUMBS = 8;
const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** Whether a file may be shown as a picture: parameters and letter case are ignored. */
export function isPassiveImageMime(mime: string): boolean { return isPassiveRasterImageMime(mime); }

const STATUS_LABEL: Readonly<Record<ChildHandoverStatus, readonly [MessageKey, BadgeTone]>> = {
  completed: ['handover.finished', 'success'],
  stopped: ['workspacePages.sessionStatus.Stopped', 'warning'],
};
const QUIET = 'text-xs text-muted-foreground';
const WELL = 'max-h-40 overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted/50 p-2 font-mono text-2xs leading-5 text-foreground';
const DOWNLOAD_LINK = 'inline-flex h-6 shrink-0 items-center justify-center rounded-md bg-secondary px-2 text-2xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45';

interface FileRef { readonly hash: string; readonly mime: string; readonly filename: string; readonly sizeBytes: number }
interface ParsedAssetMeta {
  readonly id: AssetCatalogId; readonly relativePath: string; readonly stagedPath: string | null;
  readonly file: FileRef; readonly previewFile: FileRef | null; readonly measures: AssetMeasures | null; readonly description: string | null;
}
interface AssetRowView {
  readonly key: string; readonly prefix: string; readonly id: string; readonly thumbSrc: string | null;
  readonly alt: string; readonly pathText: string; readonly pathMuted?: boolean | undefined;
  readonly measures: string | null; readonly caption: string | null; readonly downloadHref: string; readonly filename: string;
}

const isObj = (v: unknown): v is Readonly<Record<string, unknown>> => typeof v === 'object' && v !== null && !Array.isArray(v);
const numOf = (o: Readonly<Record<string, unknown>>, k: string): number | null => (typeof o[k] === 'number' && Number.isFinite(o[k]) ? o[k] : null);

function readFileRef(v: unknown): FileRef | null {
  if (!isObj(v)) return null;
  const [hash, mime, filename, sizeBytes] = [v['hash'], v['mime'], v['filename'], v['size_bytes']];
  return typeof hash === 'string' && typeof mime === 'string' && typeof filename === 'string' && typeof sizeBytes === 'number'
    ? { hash, mime, filename, sizeBytes } : null;
}

function readMeasures(v: unknown): AssetMeasures | null {
  if (!isObj(v)) return null;
  const [w, h, ms, files, bytes] = [numOf(v, 'width_px'), numOf(v, 'height_px'), numOf(v, 'duration_ms'), numOf(v, 'file_count'), numOf(v, 'total_bytes')];
  if (w === null && h === null && ms === null && files === null && bytes === null) return null;
  return { ...(w !== null ? { width_px: w } : {}), ...(h !== null ? { height_px: h } : {}), ...(ms !== null ? { duration_ms: ms } : {}), ...(files !== null ? { file_count: files } : {}), ...(bytes !== null ? { total_bytes: bytes } : {}) };
}

function parseHandoverAssetEntries(value: Value): readonly ParsedAssetMeta[] | null {
  if (!Array.isArray(value) || value.length === 0) return null;
  const out: ParsedAssetMeta[] = [];
  for (const item of value) {
    if (!isObj(item) || !isObj(item['record'])) return null;
    const rec = item['record'];
    const [id, relativePath, file] = [rec['id'], rec['relative_path'], readFileRef(rec['file'])];
    if (typeof id !== 'string' || id.length === 0 || typeof relativePath !== 'string' || relativePath.length === 0 || file === null) return null;
    const [stagedRaw, descRaw] = [item['staged_path'], rec['description']];
    out.push({
      id, relativePath, stagedPath: typeof stagedRaw === 'string' && stagedRaw.length > 0 ? stagedRaw : null,
      file, previewFile: readFileRef(rec['preview_file']), measures: readMeasures(rec['measures']),
      description: typeof descRaw === 'string' && descRaw.trim().length > 0 ? descRaw.trim() : null,
    });
  }
  return out;
}

const metaFromRecord = (rec: AssetCatalogRecord): ParsedAssetMeta => ({
  id: rec.id, relativePath: rec.relative_path, stagedPath: null,
  file: { hash: rec.file.hash, mime: rec.file.mime, filename: rec.file.filename, sizeBytes: rec.file.size_bytes },
  previewFile: rec.preview_file != null ? { hash: rec.preview_file.hash, mime: rec.preview_file.mime, filename: rec.preview_file.filename, sizeBytes: rec.preview_file.size_bytes } : null,
  measures: rec.measures ?? null, description: rec.description?.trim() ? rec.description.trim() : null,
});

function formatMeasures(measures: AssetMeasures | null | undefined, sizeBytes: number): string | null {
  const parts: string[] = [];
  const { width_px: w, height_px: h, duration_ms: ms, file_count: files } = measures ?? {};
  if (typeof w === 'number' && typeof h === 'number' && w > 0 && h > 0) parts.push(`${String(w)} × ${String(h)}`);
  if (typeof ms === 'number' && ms > 0) {
    const t = Math.max(1, Math.floor(ms / 1_000));
    const hrs = Math.floor(t / 3_600), mins = Math.floor((t % 3_600) / 60), secs = String(t % 60).padStart(2, '0');
    parts.push(hrs > 0 ? `${String(hrs)}:${String(mins).padStart(2, '0')}:${secs}` : `${String(mins)}:${secs}`);
  }
  if (typeof files === 'number') parts.push(tr(files === 1 ? 'assets.files.one' : 'assets.files.other', { n: files }));
  if (Number.isFinite(sizeBytes) && sizeBytes > 0) parts.push(formatBytes(sizeBytes));
  return parts.length > 0 ? parts.join(' · ') : null;
}

function joinCaption(prompt: string | null | undefined, desc: string | null | undefined): string | null {
  const [p, d] = [prompt?.trim() ?? '', desc?.trim() ?? ''];
  return p.length > 0 && d.length > 0 && d !== p ? `${p} — ${d}` : p || d || null;
}

function thumbUrlFor(
  file: { readonly hash: string; readonly mime: string },
  preview: { readonly hash: string; readonly mime: string } | null | undefined,
  assetId: AssetCatalogId | undefined,
  apiBaseUrl: string,
  assetContentUrl?: (assetId: AssetCatalogId) => string,
): string | null {
  if (isPassiveImageMime(file.mime)) return assetId !== undefined && assetContentUrl !== undefined ? assetContentUrl(assetId) : buildAssetUrl(apiBaseUrl, file.hash);
  return preview != null && isPassiveImageMime(preview.mime) ? buildAssetUrl(apiBaseUrl, preview.hash) : null;
}

const formatValue = (value: Value): string => (typeof value === 'string' ? value : JSON.stringify(value, null, 2));

/** Who wrote the prose: agent, CLI and model (the CLI's own default when none was named). */
export function formatNoteAttribution(by: AgentAttribution): string {
  const model = by.model_id != null && by.model_id.length > 0 ? by.model_id : tr('summary.defaultModel');
  return `${by.agent_name} · ${by.harness_display_name} · ${model}`;
}

function Section(props: { readonly title: string; readonly count?: number | undefined; readonly testId: string; readonly children: ReactNode }): ReactElement {
  return <section data-testid={props.testId} className="space-y-1.5"><SectionHeading title={props.title} count={props.count} />{props.children}</section>;
}

function AssetList(props: { readonly rows: readonly AssetRowView[]; readonly listTestId?: string | undefined; readonly boxed?: boolean | undefined }): ReactElement {
  return (
    <ul {...(props.boxed === true ? part('well') : {})} data-testid={props.listTestId} className={props.boxed === true ? 'divide-y divide-border rounded-md border border-border bg-muted/30 px-2.5' : 'divide-y divide-border'}>
      {props.rows.map((r) => (
        <li key={r.key} data-testid={`${r.prefix}-${r.id}`} className="flex items-start gap-3 py-2">
          {r.thumbSrc !== null ? <img {...part('well')} src={r.thumbSrc} alt={r.alt} loading="lazy" data-testid={`${r.prefix}-thumb-${r.id}`} className="size-12 shrink-0 rounded-md bg-muted object-cover" /> : null}
          <div className="min-w-0 flex-1 space-y-0.5">
            <p className={r.pathMuted === true ? 'truncate font-mono text-2xs text-muted-foreground' : 'truncate font-mono text-2xs font-medium text-foreground'} title={r.pathText}>{r.pathText}</p>
            {r.measures !== null ? <p data-testid={`${r.prefix}-measures-${r.id}`} className="text-2xs tabular-nums text-muted-foreground">{r.measures}</p> : null}
            {r.caption !== null ? <p data-testid={`${r.prefix}-caption-${r.id}`} className="line-clamp-2 text-2xs text-muted-foreground" title={r.caption}>{r.caption}</p> : null}
          </div>
          <a {...part('button', { variant: 'secondary', size: 'xs' })} href={r.downloadHref} download={r.filename} data-testid={`${r.prefix}-download-${r.id}`} className={DOWNLOAD_LINK}>{tr('handover.download')}</a>
        </li>
      ))}
    </ul>
  );
}

/** What one child session handed back: its values, branches, files and note. Data comes in as props. */
export function HandoverDrawer(props: HandoverDrawerProps): ReactElement {
  const { handover, flowName, apiBaseUrl, loopPassLimit, catalogAssets, assetContentUrl, assetPrompts, onWriteAsText, writingText = false, onClose } = props;
  const { t } = useI18n();
  const [statusKey, statusTone] = STATUS_LABEL[handover.status];
  const values = Object.entries(handover.values);
  const [reason, noteText, attribution] = [handover.reason?.trim() ?? '', handover.note_text?.trim() ?? '', handover.note_attribution ?? null];

  const valueAssetLists = new Map<string, readonly ParsedAssetMeta[]>();
  const metaByHash = new Map<string, ParsedAssetMeta>(), metaByPath = new Map<string, ParsedAssetMeta>();
  for (const rec of catalogAssets ?? []) { const m = metaFromRecord(rec); if (!metaByHash.has(m.file.hash)) metaByHash.set(m.file.hash, m); }
  for (const [name, value] of values) {
    const entries = parseHandoverAssetEntries(value);
    if (entries === null) continue;
    valueAssetLists.set(name, entries);
    for (const e of entries) { metaByHash.set(e.file.hash, e); if (e.stagedPath !== null) metaByPath.set(e.stagedPath, e); }
  }
  const shownHashes = new Set<string>(handover.assets.map((i: HandoverAssetItem) => i.asset.hash));
  for (const list of valueAssetLists.values()) for (const e of list) shownHashes.add(e.file.hash);
  const extraCatalog = (catalogAssets ?? []).map(metaFromRecord).filter((m) => !shownHashes.has(m.file.hash));

  const thumbs = new Map<string, string>();
  const take = (key: string, src: string | null): string | null => {
    if (src === null || thumbs.size >= MAX_HANDOVER_THUMBS) return null;
    thumbs.set(key, src);
    return src;
  };
  const metaRow = (e: ParsedAssetMeta, prefix: string, key: string): AssetRowView => ({
    key, prefix, id: e.id, alt: e.relativePath, pathText: e.relativePath, filename: e.file.filename,
    thumbSrc: take(key, thumbUrlFor(e.file, e.previewFile, e.id, apiBaseUrl, assetContentUrl)),
    measures: formatMeasures(e.measures, e.file.sizeBytes),
    caption: joinCaption(assetPrompts?.[e.id] ?? assetPrompts?.[e.file.hash], e.description),
    downloadHref: assetContentUrl?.(e.id) ?? buildAssetUrl(apiBaseUrl, e.file.hash),
  });
  const valueRows = new Map<string, readonly AssetRowView[]>(
    [...valueAssetLists].map(([name, list]) => [name, list.map((e) => metaRow(e, 'handover-value-asset', `val:${name}:${e.id}:${e.relativePath}`))]),
  );
  const fileRows: readonly AssetRowView[] = handover.assets.map((item) => {
    const meta = metaByPath.get(item.path) ?? metaByHash.get(item.asset.hash);
    return {
      key: item.path, prefix: 'handover-asset', id: item.asset.hash, alt: item.asset.filename, pathText: item.path, pathMuted: true, filename: item.asset.filename,
      thumbSrc: take(`file:${item.path}`, thumbUrlFor(item.asset, meta?.previewFile, meta?.id, apiBaseUrl, assetContentUrl)),
      measures: formatMeasures(meta?.measures, item.asset.size_bytes),
      caption: joinCaption((meta !== undefined ? assetPrompts?.[meta.id] : undefined) ?? assetPrompts?.[item.asset.hash], meta?.description),
      downloadHref: buildAssetUrl(apiBaseUrl, item.asset.hash),
    };
  });
  const extraRows: readonly AssetRowView[] = extraCatalog.map((e) => metaRow(e, 'handover-collected-asset', `extra:${e.id}`));

  return (
    <DrawerShell title={t('handover.title')} subtitle={flowName !== undefined && flowName.trim().length > 0 ? flowName : handover.flow_id} onClose={onClose} testId="handover-drawer" storageKey="prometheon.handoverDrawer.width">
      <div className="space-y-5">
        <div className="flex items-center gap-2">
          <Badge tone={statusTone} testId="handover-status">{t(statusKey)}</Badge>
          {loopPassLimit !== undefined ? <span data-testid="handover-pass" className="text-xs tabular-nums text-muted-foreground">{t('handover.pass', { n: Math.max(1, handover.parent_iteration), max: loopPassLimit })}</span> : null}
          {reason.length > 0 ? <span data-testid="handover-reason" className="min-w-0 truncate text-xs text-muted-foreground" title={reason}>{reason}</span> : null}
        </div>
        <Section title={t('replay.values')} count={values.length} testId="handover-values">
          {values.length === 0 ? <p className={QUIET}>{t('handover.noValues')}</p> : (
            <dl className="space-y-2">
              {values.map(([name, value]) => {
                const rows = valueRows.get(name);
                return (
                  <div key={name} data-testid={`handover-value-${name}`} className="space-y-1">
                    <dt className="font-mono text-2xs text-muted-foreground">{name}</dt>
                    {rows !== undefined ? <dd><AssetList rows={rows} listTestId={`handover-value-assets-${name}`} boxed /></dd> : <dd className={WELL}>{formatValue(value)}</dd>}
                  </div>
                );
              })}
            </dl>
          )}
        </Section>
        <Section title={t('handover.delivered')} count={handover.deliveries.length} testId="handover-deliveries">
          {handover.deliveries.length === 0 ? <p className={QUIET}>{t('handover.noBranchWork')}</p> : (
            <ul className="space-y-1">
              {handover.deliveries.map((d) => (
                <li key={d.folder_id} data-testid={`handover-delivery-${d.folder_id}`} className="flex items-baseline gap-2 text-xs">
                  <span className="min-w-0 truncate font-mono text-foreground">{d.branch}</span>
                  <span className="shrink-0 font-mono text-2xs tabular-nums text-muted-foreground">{`${d.start_commit.slice(0, 8)}..${d.head_commit.slice(0, 8)}`}</span>
                </li>
              ))}
            </ul>
          )}
        </Section>
        <Section title={t('handover.files')} count={handover.assets.length} testId="handover-assets">
          {fileRows.length === 0 ? <p className={QUIET}>{t('handover.noFiles')}</p> : <AssetList rows={fileRows} />}
        </Section>
        {extraRows.length > 0 ? <Section title={t('handover.collected')} count={extraRows.length} testId="handover-collected-assets"><AssetList rows={extraRows} /></Section> : null}
        <Section title={t('chat.note')} testId="handover-notes">
          <p className={QUIET}>{t('handover.byApp')}</p>
          <p data-testid="handover-note" className={WELL}>{handover.deterministic_note}</p>
          {noteText.length > 0 ? (
            <div className="space-y-1.5 pt-1">
              <Badge tone="accent" testId="handover-note-attribution">{attribution !== null ? t('handover.writtenBy', { who: formatNoteAttribution(attribution) }) : t('handover.byAgent')}</Badge>
              <p data-testid="handover-note-text" className="whitespace-pre-wrap break-words text-xs leading-5 text-foreground">{noteText}</p>
            </div>
          ) : null}
          {onWriteAsText !== undefined ? <Button variant="secondary" size="sm" testId="handover-write-text" disabled={writingText} onClick={onWriteAsText}>{t(writingText ? 'handover.writing' : 'handover.writeAsText')}</Button> : null}
        </Section>
      </div>
    </DrawerShell>
  );
}

export default HandoverDrawer;
