import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import {
  ART_AVOID_MAX, ART_PALETTE_MAX, ART_REFERENCES_MAX, ART_REFERENCE_MAX_BYTES, ART_REFERENCE_MIMES,
  ART_SIZES_MAX, ART_STYLE_MAX_CHARS, DEFAULT_PALETTE_HEX, HEX_COLOR_PLACEHOLDER, PICTURE_SIDE_MAX_PX,
  PICTURE_SIDE_MIN_PX, cleanReferenceLabel, isArtReferenceMime, isValidHexColor, normalizeHexColor,
  validateArtDirection,
} from '@prometheon/contracts';
import type {
  ArtDirection, ArtDirectionDraft, ArtDirectionResponse, ArtReferenceId, Project, SaveArtDirectionRequest,
} from '@prometheon/contracts';
import {
  ART_DIRECTION_CONFLICT_MESSAGE, ART_DIRECTION_INVALID_MESSAGE, ART_REFERENCE_NOT_SUPPORTED_MESSAGE, ART_REFERENCE_TOO_LARGE_MESSAGE,
  createArtDirectionApiClient, useProjectStore,
} from '@prometheon/domain';
import type { ArtDirectionApiClient } from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  FieldErrorText,
  Icon,
  Input,
  PageContainer,
  Panel,
  SectionHeading,
  Textarea,
  formatNumber,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';

// The client's own plain sentences, each worded in the language in force; the daemon's text is shown as sent.
const ART_MESSAGE_KEYS: ReadonlyMap<string, MessageKey> = new Map<string, MessageKey>([
  [ART_DIRECTION_CONFLICT_MESSAGE, 'artMessage.conflict'],
  [ART_DIRECTION_INVALID_MESSAGE, 'artMessage.invalid'],
  [ART_REFERENCE_NOT_SUPPORTED_MESSAGE, 'artMessage.notSupported'],
  [ART_REFERENCE_TOO_LARGE_MESSAGE, 'artMessage.tooLarge'],
]);
const shownArtMessage = (message: string): string => {
  const key = ART_MESSAGE_KEYS.get(message);
  return key === undefined ? message : translate(getLocale(), key);
};

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

const COPY = {
  get pageTitle(): string { return tr('artDir.pageTitle'); },
  get pageSubtitle(): string { return tr('artDir.pageSubtitle'); },
  get unsavedBadge(): string { return tr('artDir.unsavedBadge'); },
  get savedBadge(): string { return tr('artDir.savedBadge'); },
  get saveButton(): string { return tr('artDir.saveButton'); },
  get savingButton(): string { return tr('artDir.savingButton'); },
  get loading(): string { return tr('artDir.loading'); },
  get conflictTitle(): string { return tr('artDir.conflictTitle'); },
  get reloadButton(): string { return tr('artDir.reloadButton'); },
  get errorTitle(): string { return tr('artDir.errorTitle'); },
  get styleTitle(): string { return tr('artDir.styleTitle'); },
  get styleLabel(): string { return tr('artDir.styleLabel'); },
  get stylePlaceholder(): string { return tr('artDir.stylePlaceholder'); },
  get paletteTitle(): string { return tr('artDir.paletteTitle'); },
  get paletteEmpty(): string { return tr('artDir.paletteEmpty'); },
  swatchHexPlaceholder: HEX_COLOR_PLACEHOLDER,
  get swatchNamePlaceholder(): string { return tr('artDir.swatchNamePlaceholder'); },
  get addSwatch(): string { return tr('artDir.addSwatch'); },
  get avoidTitle(): string { return tr('artDir.avoidTitle'); },
  get avoidEmpty(): string { return tr('artDir.avoidEmpty'); },
  get avoidPlaceholder(): string { return tr('artDir.avoidPlaceholder'); },
  get addAvoid(): string { return tr('artDir.addAvoid'); },
  get sizesTitle(): string { return tr('artDir.sizesTitle'); },
  get sizesEmpty(): string { return tr('artDir.sizesEmpty'); },
  get sizeLabelPlaceholder(): string { return tr('artDir.sizeLabelPlaceholder'); },
  get sizeWidthPlaceholder(): string { return tr('artDir.sizeWidthPlaceholder'); },
  get sizeHeightPlaceholder(): string { return tr('artDir.sizeHeightPlaceholder'); },
  sizeBy: '×',
  sizeUnit: 'px',
  get addSize(): string { return tr('artDir.addSize'); },
  get referencesTitle(): string { return tr('artDir.referencesTitle'); },
  get referencesEmpty(): string { return tr('artDir.referencesEmpty'); },
  get uploadReference(): string { return tr('artDir.uploadReference'); },
  get referenceNotePlaceholder(): string { return tr('artDir.referenceNotePlaceholder'); },
  get referenceAltFallback(): string { return tr('artDir.referenceAltFallback'); },
  get moveUp(): string { return tr('artDir.moveUp'); },
  get moveDown(): string { return tr('artDir.moveDown'); },
  get remove(): string { return tr('artDir.remove'); },
  styleCounter: (used: number, max: number): string => `${formatNumber(used, getLocale())} / ${formatNumber(max, getLocale())}`,
  countOf: (count: number, max: number): string => `${String(count)} / ${String(max)}`,
  assetsMadeBefore: (count: number): string =>
    tr(count === 1 ? 'artDir.assetsMadeBefore.one' : 'artDir.assetsMadeBefore.other', { n: formatNumber(count, getLocale()) }),
  swatchHexAria: (n: number): string => tr('artDir.swatchHexAria', { n }),
  swatchNameAria: (n: number): string => tr('artDir.swatchNameAria', { n }),
  swatchUpAria: (n: number): string => tr('artDir.swatchUpAria', { n }),
  swatchDownAria: (n: number): string => tr('artDir.swatchDownAria', { n }),
  swatchRemoveAria: (n: number): string => tr('artDir.swatchRemoveAria', { n }),
  avoidLineAria: (n: number): string => tr('artDir.avoidLineAria', { n }),
  avoidRemoveAria: (n: number): string => tr('artDir.avoidRemoveAria', { n }),
  sizeLabelAria: (n: number): string => tr('artDir.sizeLabelAria', { n }),
  sizeWidthAria: (n: number): string => tr('artDir.sizeWidthAria', { n }),
  sizeHeightAria: (n: number): string => tr('artDir.sizeHeightAria', { n }),
  sizeRemoveAria: (n: number): string => tr('artDir.sizeRemoveAria', { n }),
  referenceNoteAria: (n: number): string => tr('artDir.referenceNoteAria', { n }),
  referenceUpAria: (n: number): string => tr('artDir.referenceUpAria', { n }),
  referenceDownAria: (n: number): string => tr('artDir.referenceDownAria', { n }),
  referenceRemoveAria: (n: number): string => tr('artDir.referenceRemoveAria', { n }),
} as const;

export interface ArtDirectionTabProps {
  readonly project: Project;
  readonly artDirectionClient?: ArtDirectionApiClient | undefined;
}

interface SwatchRow { readonly key: string; readonly hex: string; readonly name: string; }
interface AvoidRow { readonly key: string; readonly text: string; }
interface SizeRow { readonly key: string; readonly label: string; readonly width: string; readonly height: string; }
interface ReferenceRow { readonly id: ArtReferenceId; readonly filename: string; readonly note: string; }
interface FormDraft {
  readonly style: string;
  readonly palette: readonly SwatchRow[];
  readonly avoid: readonly AvoidRow[];
  readonly sizes: readonly SizeRow[];
  readonly references: readonly ReferenceRow[];
}

const DEFAULT_SIZE_PX = '1024';
let nextRowSeq = 0;
const makeKey = (prefix: string): string => `${prefix}_${String(++nextRowSeq)}`;

function draftFromArt(art: ArtDirection): FormDraft {
  return {
    style: art.style ?? '',
    palette: (art.palette ?? []).map((c) => ({ key: makeKey('pal'), hex: c.hex, name: c.name ?? '' })),
    avoid: (art.avoid ?? []).map((text) => ({ key: makeKey('avd'), text })),
    sizes: (art.sizes ?? []).map((s) => ({
      key: makeKey('sz'), label: s.label, width: String(s.size.width), height: String(s.size.height),
    })),
    references: (art.references ?? []).map((r) => ({ id: r.id, filename: r.file.filename, note: r.note ?? '' })),
  };
}

function mergeServerReferences(current: readonly ReferenceRow[], server: ArtDirection): readonly ReferenceRow[] {
  const serverRefs = server.references ?? [];
  const serverById = new Map(serverRefs.map((r) => [r.id, r]));
  const kept: ReferenceRow[] = [];
  const seen = new Set<ArtReferenceId>();
  for (const row of current) {
    const match = serverById.get(row.id);
    if (match !== undefined) { kept.push({ id: match.id, filename: match.file.filename, note: row.note }); seen.add(match.id); }
  }
  for (const ref of serverRefs) {
    if (!seen.has(ref.id)) kept.push({ id: ref.id, filename: ref.file.filename, note: ref.note ?? '' });
  }
  return kept;
}

function moveItem<T>(items: readonly T[], index: number, delta: -1 | 1): readonly T[] {
  const target = index + delta;
  if (target < 0 || target >= items.length) return items;
  const copy = [...items];
  const a = copy[index];
  const b = copy[target];
  if (a === undefined || b === undefined) return items;
  copy[index] = b;
  copy[target] = a;
  return copy;
}

const parseSide = (raw: string): number => (raw.trim().length === 0 ? Number.NaN : Number(raw.trim()));

function toValidationInput(draft: FormDraft): ArtDirectionDraft {
  return {
    style: draft.style,
    palette: draft.palette.map((c) => ({ hex: c.hex, name: c.name.length > 0 ? c.name : null })),
    avoid: draft.avoid.map((a) => a.text),
    sizes: draft.sizes.map((s) => ({ label: s.label, size: { width: parseSide(s.width), height: parseSide(s.height) } })),
    references: draft.references.map((r) => ({ note: r.note.length > 0 ? r.note : null })),
  };
}

function toSaveRequest(draft: FormDraft, baseRevision: number): SaveArtDirectionRequest {
  return {
    style: draft.style,
    palette: draft.palette.map((c) => ({ hex: normalizeHexColor(c.hex) ?? c.hex, name: c.name.trim() || null })),
    avoid: draft.avoid.map((a) => a.text.trim()).filter((line) => line.length > 0),
    sizes: draft.sizes.map((s) => ({ label: s.label.trim(), size: { width: Number(s.width.trim()), height: Number(s.height.trim()) } })),
    references: draft.references.map((r) => ({ id: r.id, note: r.note.trim() || null })),
    base_revision: baseRevision,
  };
}

const snapshotKey = (d: FormDraft): string => JSON.stringify([
  d.style, d.palette.map((c) => [c.hex, c.name]), d.avoid.map((a) => a.text),
  d.sizes.map((s) => [s.label, s.width, s.height]), d.references.map((r) => [r.id, r.note]),
]);

interface OrderRemoveProps {
  readonly busy: boolean; readonly isFirst: boolean; readonly isLast: boolean;
  readonly upAria: string; readonly downAria: string; readonly removeAria: string;
  readonly upTestId: string; readonly downTestId: string; readonly removeTestId: string;
  readonly onUp: () => void; readonly onDown: () => void; readonly onRemove: () => void;
}

function OrderRemoveControls(p: OrderRemoveProps): ReactElement {
  return (
    <div className="flex items-center gap-1">
      <Button type="button" variant="ghost" size="icon-sm" disabled={p.busy || p.isFirst} ariaLabel={p.upAria} title={COPY.moveUp} onClick={p.onUp} testId={p.upTestId}><Icon name="arrow-up" className="h-3.5 w-3.5" aria-hidden="true" /></Button>
      <Button type="button" variant="ghost" size="icon-sm" disabled={p.busy || p.isLast} ariaLabel={p.downAria} title={COPY.moveDown} onClick={p.onDown} testId={p.downTestId}><Icon name="arrow-down" className="h-3.5 w-3.5" aria-hidden="true" /></Button>
      <Button type="button" variant="ghost" size="icon-sm" disabled={p.busy} ariaLabel={p.removeAria} title={COPY.remove} onClick={p.onRemove} testId={p.removeTestId}><Icon name="trash-2" className="h-3.5 w-3.5" aria-hidden="true" /></Button>
    </div>
  );
}

export function ArtDirectionTab(props: ArtDirectionTabProps): ReactElement {
  const { project, artDirectionClient } = props;
  useI18n();
  const apiBaseUrl = resolveApiBaseUrl();
  const client = useMemo<ArtDirectionApiClient>(
    () => artDirectionClient ?? createArtDirectionApiClient(apiBaseUrl),
    [apiBaseUrl, artDirectionClient],
  );

  const response: ArtDirectionResponse | undefined = useProjectStore((s) => s.artDirectionByProject[project.id]);
  const loading = useProjectStore((s) => s.loadingArtDirection);
  const saving = useProjectStore((s) => s.savingArtDirection);
  const conflictMessage = useProjectStore((s) => s.artDirectionConflict);
  const storeError = useProjectStore((s) => s.errorMessage);
  const serverFieldErrors = useProjectStore((s) => s.fieldErrors);

  const [draft, setDraft] = useState<FormDraft>(() => draftFromArt(response?.art_direction ?? {}));
  const [cleanKey, setCleanKey] = useState<string>(() => snapshotKey(draftFromArt(response?.art_direction ?? {})));
  const [loadedProjectId, setLoadedProjectId] = useState<string | null>(response !== undefined ? project.id : null);
  const [localErrorState, setLocalErrorState] = useState<{ readonly projectId: string; readonly message: string } | null>(null);
  const [savedProjectId, setSavedProjectId] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const syncDraft = useCallback((res: ArtDirectionResponse): void => {
    const next = draftFromArt(res.art_direction);
    setDraft(next);
    setCleanKey(snapshotKey(next));
    setLoadedProjectId(project.id);
  }, [project.id]);

  useEffect(() => {
    let active = true;
    void useProjectStore.getState().loadArtDirection(client, project.id).then((res) => {
      if (active && res !== null) syncDraft(res);
    });
    return (): void => { active = false; };
  }, [client, project.id, syncDraft]);

  const validationErrors = useMemo(() => validateArtDirection(toValidationInput(draft)), [draft]);
  const fieldErrorMap = useMemo<Readonly<Record<string, string>>>(() => {
    const map: Record<string, string> = { ...serverFieldErrors };
    for (const err of validationErrors) map[err.field] ??= err.message;
    return map;
  }, [serverFieldErrors, validationErrors]);

  const localError = localErrorState?.projectId === project.id ? localErrorState.message : null;
  const savedFlag = savedProjectId === project.id;
  const isLoaded = loadedProjectId === project.id || response !== undefined;
  const isDirty = snapshotKey(draft) !== cleanKey;
  const isBusy = loading || saving;
  const canSave = !isBusy && isLoaded && isDirty && validationErrors.length === 0;
  const styleLength = Array.from(draft.style).length;
  const assetsMadeBefore = response?.assets_made_before ?? 0;
  const bannerMessages = [localError, storeError].filter((m): m is string => m !== null && m.trim().length > 0).map(shownArtMessage);

  function editDraft(updater: (prev: FormDraft) => FormDraft): void {
    setDraft(updater);
    setSavedProjectId(null);
    setLocalErrorState(null);
    if (storeError !== null || Object.keys(serverFieldErrors).length > 0) useProjectStore.getState().clearErrors();
  }

  async function handleSave(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (!canSave) return;
    setLocalErrorState(null);
    setSavedProjectId(null);
    const saved = await useProjectStore.getState().saveArtDirection(client, project.id, toSaveRequest(draft, response?.revision ?? 0));
    if (saved !== null) { syncDraft(saved); setSavedProjectId(project.id); }
  }

  async function handleReload(): Promise<void> {
    setLocalErrorState(null);
    setSavedProjectId(null);
    const fresh = await useProjectStore.getState().loadArtDirection(client, project.id);
    if (fresh !== null) syncDraft(fresh);
  }

  function applyReferenceUpdate(updated: ArtDirectionResponse | null): void {
    if (updated === null) return;
    if (!isDirty) syncDraft(updated);
    else setDraft((prev) => ({ ...prev, references: mergeServerReferences(prev.references, updated.art_direction) }));
  }

  async function handleFileSelect(event: ChangeEvent<HTMLInputElement>): Promise<void> {
    const file = event.target.files?.[0];
    event.target.value = '';
    if (file === undefined) return;
    setLocalErrorState(null);
    if (file.size > ART_REFERENCE_MAX_BYTES) { setLocalErrorState({ projectId: project.id, message: ART_REFERENCE_TOO_LARGE_MESSAGE }); return; }
    if (file.type.trim().length > 0 && !isArtReferenceMime(file.type)) { setLocalErrorState({ projectId: project.id, message: ART_REFERENCE_NOT_SUPPORTED_MESSAGE }); return; }
    applyReferenceUpdate(await useProjectStore.getState().uploadArtReference(client, project.id, file, cleanReferenceLabel(file.name)));
  }

  async function handleRemoveReference(refId: ArtReferenceId): Promise<void> {
    setLocalErrorState(null);
    applyReferenceUpdate(await useProjectStore.getState().deleteArtReference(client, project.id, refId));
  }

  return (
    <section data-testid="art-direction-tab" className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide" className="gap-5 [&>*]:max-w-5xl">
        <form onSubmit={(e): void => { void handleSave(e); }} noValidate className="space-y-5" data-testid="art-direction-form">
          <div className="flex min-w-0 flex-col gap-1">
            <SectionHeading
              title={COPY.pageTitle}
              hint={
                isDirty ? <Badge tone="warning" testId="art-direction-dirty-badge">{COPY.unsavedBadge}</Badge>
                  : savedFlag ? <Badge tone="success" testId="art-direction-saved-badge"><Icon name="check-circle-2" className="h-3 w-3" aria-hidden="true" /><span>{COPY.savedBadge}</span></Badge>
                  : undefined
              }
              actions={
                <Button type="submit" variant="primary" size="sm" disabled={!canSave} testId="art-direction-save-button">
                  <Icon name="save" className="h-3.5 w-3.5" aria-hidden="true" /><span>{saving ? COPY.savingButton : COPY.saveButton}</span>
                </Button>
              }
            />
            <p className="max-w-2xl text-xs leading-relaxed text-muted-foreground">{COPY.pageSubtitle}</p>
            {assetsMadeBefore > 0 ? <p data-testid="art-direction-assets-before-note" className="text-xs tabular-nums text-muted-foreground">{COPY.assetsMadeBefore(assetsMadeBefore)}</p> : null}
          </div>

          {conflictMessage !== null ? (
            <div role="alert" data-testid="art-direction-conflict-banner" className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-status-warning/50 bg-status-warning/10 px-3.5 py-2.5 text-foreground">
              <div className="min-w-0 flex-1">
                <p className="text-xs font-semibold text-status-warning">{COPY.conflictTitle}</p>
                <p className="mt-0.5 text-xs text-foreground/90">{shownArtMessage(conflictMessage)}</p>
              </div>
              <Button type="button" variant="secondary" size="sm" disabled={loading} onClick={(): void => { void handleReload(); }} testId="art-direction-reload-button">
                <Icon name="refresh-cw" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" /><span>{COPY.reloadButton}</span>
              </Button>
            </div>
          ) : null}

          <ErrorBanner title={COPY.errorTitle} messages={bannerMessages} onDismiss={(): void => { setLocalErrorState(null); useProjectStore.getState().clearErrors(); }} testId="art-direction-error-banner" />

          {loading && !isLoaded ? (
            <p data-testid="art-direction-loading" className="text-xs text-muted-foreground">{COPY.loading}</p>
          ) : (
            <div className="space-y-5">
              <Panel title={COPY.styleTitle} headerRight={<span data-testid="art-style-counter" className={styleLength > ART_STYLE_MAX_CHARS ? 'text-xs font-medium tabular-nums text-destructive' : 'text-xs tabular-nums text-muted-foreground'}>{COPY.styleCounter(styleLength, ART_STYLE_MAX_CHARS)}</span>}>
                <Textarea id="art-direction-style" ariaLabel={COPY.styleLabel} placeholder={COPY.stylePlaceholder} rows={5} value={draft.style} disabled={isBusy} ariaInvalid={fieldErrorMap['style'] !== undefined} onChange={(e): void => { editDraft((p) => ({ ...p, style: e.target.value })); }} testId="art-style-textarea" />
                <FieldErrorText message={fieldErrorMap['style']} testId="art-style-error" />
              </Panel>

              <Panel title={COPY.paletteTitle} headerRight={<><span data-testid="art-palette-count" className="text-xs tabular-nums text-muted-foreground">{COPY.countOf(draft.palette.length, ART_PALETTE_MAX)}</span><Button type="button" variant="secondary" size="sm" disabled={isBusy || draft.palette.length >= ART_PALETTE_MAX} onClick={(): void => { editDraft((p) => ({ ...p, palette: [...p.palette, { key: makeKey('pal'), hex: DEFAULT_PALETTE_HEX, name: '' }] })); }} testId="art-palette-add"><Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" /><span>{COPY.addSwatch}</span></Button></>}>
                {draft.palette.length === 0 ? <p className="text-xs text-muted-foreground">{COPY.paletteEmpty}</p> : (
                  <ul className="space-y-2.5" data-testid="art-palette-list">
                    {draft.palette.map((swatch, idx) => {
                      const hexErr = fieldErrorMap[`palette[${String(idx)}].hex`];
                      const nameErr = fieldErrorMap[`palette[${String(idx)}].name`];
                      return (
                        <li key={swatch.key} data-testid={`art-palette-row-${String(idx)}`} className="space-y-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span {...part('well')} data-testid={`art-palette-swatch-${String(idx)}`} aria-hidden="true" className="size-7 shrink-0 rounded-sm border border-border bg-muted" style={isValidHexColor(swatch.hex) ? { backgroundColor: swatch.hex } : undefined} />
                            <Input value={swatch.hex} placeholder={COPY.swatchHexPlaceholder} disabled={isBusy} ariaLabel={COPY.swatchHexAria(idx + 1)} ariaInvalid={hexErr !== undefined} className="w-28 font-mono tabular-nums" onChange={(e): void => { const v = e.target.value; editDraft((p) => ({ ...p, palette: p.palette.map((c, i) => (i === idx ? { ...c, hex: v } : c)) })); }} testId={`art-palette-hex-${String(idx)}`} />
                            <Input value={swatch.name} placeholder={COPY.swatchNamePlaceholder} disabled={isBusy} ariaLabel={COPY.swatchNameAria(idx + 1)} ariaInvalid={nameErr !== undefined} className="min-w-36 flex-1" onChange={(e): void => { const v = e.target.value; editDraft((p) => ({ ...p, palette: p.palette.map((c, i) => (i === idx ? { ...c, name: v } : c)) })); }} testId={`art-palette-name-${String(idx)}`} />
                            <OrderRemoveControls busy={isBusy} isFirst={idx === 0} isLast={idx === draft.palette.length - 1} upAria={COPY.swatchUpAria(idx + 1)} downAria={COPY.swatchDownAria(idx + 1)} removeAria={COPY.swatchRemoveAria(idx + 1)} upTestId={`art-palette-up-${String(idx)}`} downTestId={`art-palette-down-${String(idx)}`} removeTestId={`art-palette-remove-${String(idx)}`} onUp={(): void => { editDraft((p) => ({ ...p, palette: moveItem(p.palette, idx, -1) })); }} onDown={(): void => { editDraft((p) => ({ ...p, palette: moveItem(p.palette, idx, 1) })); }} onRemove={(): void => { editDraft((p) => ({ ...p, palette: p.palette.filter((_, i) => i !== idx) })); }} />
                          </div>
                          <FieldErrorText message={hexErr} testId={`art-palette-hex-error-${String(idx)}`} />
                          <FieldErrorText message={nameErr} testId={`art-palette-name-error-${String(idx)}`} />
                        </li>
                      );
                    })}
                  </ul>
                )}
                <FieldErrorText message={fieldErrorMap['palette']} testId="art-palette-error" />
              </Panel>

              <Panel title={COPY.avoidTitle} headerRight={<><span data-testid="art-avoid-count" className="text-xs tabular-nums text-muted-foreground">{COPY.countOf(draft.avoid.length, ART_AVOID_MAX)}</span><Button type="button" variant="secondary" size="sm" disabled={isBusy || draft.avoid.length >= ART_AVOID_MAX} onClick={(): void => { editDraft((p) => ({ ...p, avoid: [...p.avoid, { key: makeKey('avd'), text: '' }] })); }} testId="art-avoid-add"><Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" /><span>{COPY.addAvoid}</span></Button></>}>
                {draft.avoid.length === 0 ? <p className="text-xs text-muted-foreground">{COPY.avoidEmpty}</p> : (
                  <ul className="space-y-2" data-testid="art-avoid-list">
                    {draft.avoid.map((row, idx) => {
                      const err = fieldErrorMap[`avoid[${String(idx)}]`];
                      return (
                        <li key={row.key} className="space-y-1">
                          <div className="flex items-center gap-2">
                            <Input value={row.text} placeholder={COPY.avoidPlaceholder} disabled={isBusy} ariaLabel={COPY.avoidLineAria(idx + 1)} ariaInvalid={err !== undefined} className="flex-1" onChange={(e): void => { const v = e.target.value; editDraft((p) => ({ ...p, avoid: p.avoid.map((item, i) => (i === idx ? { ...item, text: v } : item)) })); }} testId={`art-avoid-input-${String(idx)}`} />
                            <Button type="button" variant="ghost" size="icon-sm" disabled={isBusy} ariaLabel={COPY.avoidRemoveAria(idx + 1)} title={COPY.remove} onClick={(): void => { editDraft((p) => ({ ...p, avoid: p.avoid.filter((_, i) => i !== idx) })); }} testId={`art-avoid-remove-${String(idx)}`}><Icon name="trash-2" className="h-3.5 w-3.5" aria-hidden="true" /></Button>
                          </div>
                          <FieldErrorText message={err} testId={`art-avoid-error-${String(idx)}`} />
                        </li>
                      );
                    })}
                  </ul>
                )}
                <FieldErrorText message={fieldErrorMap['avoid']} testId="art-avoid-error" />
              </Panel>

              <Panel title={COPY.sizesTitle} headerRight={<><span data-testid="art-sizes-count" className="text-xs tabular-nums text-muted-foreground">{COPY.countOf(draft.sizes.length, ART_SIZES_MAX)}</span><Button type="button" variant="secondary" size="sm" disabled={isBusy || draft.sizes.length >= ART_SIZES_MAX} onClick={(): void => { editDraft((p) => ({ ...p, sizes: [...p.sizes, { key: makeKey('sz'), label: '', width: DEFAULT_SIZE_PX, height: DEFAULT_SIZE_PX }] })); }} testId="art-sizes-add"><Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" /><span>{COPY.addSize}</span></Button></>}>
                {draft.sizes.length === 0 ? <p className="text-xs text-muted-foreground">{COPY.sizesEmpty}</p> : (
                  <ul className="space-y-2.5" data-testid="art-sizes-list">
                    {draft.sizes.map((row, idx) => {
                      const labelErr = fieldErrorMap[`sizes[${String(idx)}].label`];
                      const sizeErr = fieldErrorMap[`sizes[${String(idx)}].size`];
                      return (
                        <li key={row.key} className="space-y-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <Input value={row.label} placeholder={COPY.sizeLabelPlaceholder} disabled={isBusy} ariaLabel={COPY.sizeLabelAria(idx + 1)} ariaInvalid={labelErr !== undefined} className="min-w-40 flex-1" onChange={(e): void => { const v = e.target.value; editDraft((p) => ({ ...p, sizes: p.sizes.map((item, i) => (i === idx ? { ...item, label: v } : item)) })); }} testId={`art-size-label-${String(idx)}`} />
                            <Input type="number" min={PICTURE_SIDE_MIN_PX} max={PICTURE_SIDE_MAX_PX} value={row.width} placeholder={COPY.sizeWidthPlaceholder} disabled={isBusy} ariaLabel={COPY.sizeWidthAria(idx + 1)} ariaInvalid={sizeErr !== undefined} className="w-24 tabular-nums" onChange={(e): void => { const v = e.target.value; editDraft((p) => ({ ...p, sizes: p.sizes.map((item, i) => (i === idx ? { ...item, width: v } : item)) })); }} testId={`art-size-width-${String(idx)}`} />
                            <span aria-hidden="true" className="text-xs text-muted-foreground">{COPY.sizeBy}</span>
                            <Input type="number" min={PICTURE_SIDE_MIN_PX} max={PICTURE_SIDE_MAX_PX} value={row.height} placeholder={COPY.sizeHeightPlaceholder} disabled={isBusy} ariaLabel={COPY.sizeHeightAria(idx + 1)} ariaInvalid={sizeErr !== undefined} className="w-24 tabular-nums" onChange={(e): void => { const v = e.target.value; editDraft((p) => ({ ...p, sizes: p.sizes.map((item, i) => (i === idx ? { ...item, height: v } : item)) })); }} testId={`art-size-height-${String(idx)}`} />
                            <span className="text-xs text-muted-foreground">{COPY.sizeUnit}</span>
                            <Button type="button" variant="ghost" size="icon-sm" disabled={isBusy} ariaLabel={COPY.sizeRemoveAria(idx + 1)} title={COPY.remove} onClick={(): void => { editDraft((p) => ({ ...p, sizes: p.sizes.filter((_, i) => i !== idx) })); }} testId={`art-size-remove-${String(idx)}`}><Icon name="trash-2" className="h-3.5 w-3.5" aria-hidden="true" /></Button>
                          </div>
                          <FieldErrorText message={labelErr} testId={`art-size-label-error-${String(idx)}`} />
                          <FieldErrorText message={sizeErr} testId={`art-size-dim-error-${String(idx)}`} />
                        </li>
                      );
                    })}
                  </ul>
                )}
                <FieldErrorText message={fieldErrorMap['sizes']} testId="art-sizes-error" />
              </Panel>

              <Panel title={COPY.referencesTitle} headerRight={<><span data-testid="art-references-count" className="text-xs tabular-nums text-muted-foreground">{COPY.countOf(draft.references.length, ART_REFERENCES_MAX)}</span><input ref={fileInputRef} type="file" accept={ART_REFERENCE_MIMES.join(',')} tabIndex={-1} aria-hidden="true" className="sr-only" data-testid="art-reference-file-input" onChange={(e): void => { void handleFileSelect(e); }} /><Button type="button" variant="secondary" size="sm" disabled={isBusy || draft.references.length >= ART_REFERENCES_MAX} onClick={(): void => { fileInputRef.current?.click(); }} testId="art-reference-upload-button"><Icon name="upload" className="h-3.5 w-3.5" aria-hidden="true" /><span>{COPY.uploadReference}</span></Button></>}>
                {draft.references.length === 0 ? <p className="text-xs text-muted-foreground">{COPY.referencesEmpty}</p> : (
                  <ul className="space-y-3" data-testid="art-references-list">
                    {draft.references.map((ref, idx) => {
                      const noteErr = fieldErrorMap[`references[${String(idx)}].note`];
                      return (
                        <li key={ref.id} {...part('card')} data-testid={`art-reference-row-${ref.id}`} className="flex flex-wrap items-start gap-3 rounded-lg border border-border bg-card p-2.5">
                          <img {...part('well')} src={client.referenceContentUrl(project.id, ref.id)} alt={ref.filename || COPY.referenceAltFallback} data-testid={`art-reference-img-${ref.id}`} className="size-16 shrink-0 rounded-sm border border-border bg-muted object-cover" />
                          <div className="min-w-48 flex-1 space-y-1.5">
                            <p className="truncate text-xs font-medium text-foreground">{ref.filename}</p>
                            <Input value={ref.note} placeholder={COPY.referenceNotePlaceholder} disabled={isBusy} ariaLabel={COPY.referenceNoteAria(idx + 1)} ariaInvalid={noteErr !== undefined} onChange={(e): void => { const v = e.target.value; editDraft((p) => ({ ...p, references: p.references.map((item, i) => (i === idx ? { ...item, note: v } : item)) })); }} testId={`art-reference-note-${ref.id}`} />
                            <FieldErrorText message={noteErr} testId={`art-reference-note-error-${ref.id}`} />
                          </div>
                          <OrderRemoveControls busy={isBusy} isFirst={idx === 0} isLast={idx === draft.references.length - 1} upAria={COPY.referenceUpAria(idx + 1)} downAria={COPY.referenceDownAria(idx + 1)} removeAria={COPY.referenceRemoveAria(idx + 1)} upTestId={`art-reference-up-${ref.id}`} downTestId={`art-reference-down-${ref.id}`} removeTestId={`art-reference-remove-${ref.id}`} onUp={(): void => { editDraft((p) => ({ ...p, references: moveItem(p.references, idx, -1) })); }} onDown={(): void => { editDraft((p) => ({ ...p, references: moveItem(p.references, idx, 1) })); }} onRemove={(): void => { void handleRemoveReference(ref.id); }} />
                        </li>
                      );
                    })}
                  </ul>
                )}
                <FieldErrorText message={fieldErrorMap['references']} testId="art-references-error" />
              </Panel>
            </div>
          )}
        </form>
      </PageContainer>
    </section>
  );
}
