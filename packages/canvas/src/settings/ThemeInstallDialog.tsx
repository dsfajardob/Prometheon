import { useLayoutEffect, useRef, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse,
  ExtensionCompatibility,
  InstalledThemePack,
  ThemeAssetKind,
  ThemePackAsset,
  ThemePackFile,
  ThemePackManifest,
  ThemePackMode,
  ThemePackPreview,
  ThemePackTouch,
  Value,
} from '@prometheon/contracts';
import { useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemeInstallSource, ThemePackFailure, ThemesApiClient } from '@prometheon/domain';
import {
  Button,
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  FolderPickerModal,
  Icon,
  Input,
  Protected,
  announce,
  part,
  useArmedConfirm,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { PackNotice, RawCssNoticeBlock } from './PackNotice';
import { ThemeSpecimen } from './ThemeSpecimen';
import { formatByteSize, formatSafeThemeKeys, formatThemeRefusal } from './themeRuntimeHost';

type TranslateFn = (key: MessageKey, params?: MessageParams) => string;

const VALID_MODES: readonly ThemePackMode[] = ['light', 'dark'];
const VALID_TOUCHES: readonly ThemePackTouch[] = [
  'tokens', 'fonts', 'icons', 'parts', 'layout', 'graph', 'terminal', 'images', 'sounds', 'raw_css',
];
const VALID_ASSET_KINDS: readonly ThemeAssetKind[] = ['font', 'image', 'sound'];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function toJsonValue(value: unknown): Value {
  if (value === null || typeof value === 'boolean' || typeof value === 'number' || typeof value === 'string') {
    return value;
  }
  if (Array.isArray(value)) return value.map(toJsonValue);
  if (isRecord(value)) {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, toJsonValue(v)]));
  }
  return null;
}

function toJsonRecord(value: unknown): { [key in string]: Value } | null {
  if (!isRecord(value)) return null;
  return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, toJsonValue(v)]));
}

function parseOptionalString(record: Record<string, unknown>, key: string): string | undefined {
  const val = record[key];
  return typeof val === 'string' ? val : undefined;
}

function parseAssetList(raw: unknown): ThemePackAsset[] | null {
  if (raw === undefined || raw === null) return [];
  if (!Array.isArray(raw)) return null;
  const out: ThemePackAsset[] = [];
  for (const item of raw) {
    if (!isRecord(item)) return null;
    const id = item['id'];
    const kind = VALID_ASSET_KINDS.find((k) => k === item['kind']);
    const file = item['file'];
    if (typeof id !== 'string' || kind === undefined || typeof file !== 'string') return null;
    const axesRaw = item['axes'];
    const axes = Array.isArray(axesRaw) ? axesRaw.filter((a): a is string => typeof a === 'string') : [];
    out.push({ id, kind, file, ...(axes.length > 0 ? { axes } : {}) });
  }
  return out;
}

function parseManifest(raw: unknown): ThemePackManifest | null {
  if (!isRecord(raw)) return null;
  const schemaVersion = raw['schema_version'];
  const id = raw['id'];
  const name = raw['name'];
  const version = raw['version'];
  const author = raw['author'];
  const core = raw['core'];
  const contract = raw['contract'];
  const modesRaw = raw['modes'];
  const theme = raw['theme'];
  const touchesRaw = raw['touches'];
  if (
    typeof schemaVersion !== 'number' || typeof id !== 'string' || typeof name !== 'string' ||
    typeof version !== 'string' || typeof author !== 'string' || !isRecord(core) ||
    typeof core['min'] !== 'string' || typeof contract !== 'number' || !Array.isArray(modesRaw) ||
    typeof theme !== 'string' || !Array.isArray(touchesRaw)
  ) {
    return null;
  }
  const modes: ThemePackMode[] = [];
  for (const m of modesRaw) {
    const picked = VALID_MODES.find((valid) => valid === m);
    if (picked === undefined) return null;
    modes.push(picked);
  }
  const touches: ThemePackTouch[] = [];
  for (const touch of touchesRaw) {
    const picked = VALID_TOUCHES.find((valid) => valid === touch);
    if (picked === undefined) return null;
    touches.push(picked);
  }
  const assets = parseAssetList(raw['assets']);
  if (assets === null) return null;
  const coreMax = parseOptionalString(core, 'max');
  const description = parseOptionalString(raw, 'description');
  const homepage = parseOptionalString(raw, 'homepage');
  const license = parseOptionalString(raw, 'license');
  const icons = parseOptionalString(raw, 'icons');
  const vectors = parseOptionalString(raw, 'vectors');
  const rawCss = parseOptionalString(raw, 'raw_css');
  const preview = parseOptionalString(raw, 'preview');
  const appIcon = parseOptionalString(raw, 'app_icon');
  return {
    schema_version: schemaVersion,
    id,
    name,
    ...(description !== undefined ? { description } : {}),
    version,
    author,
    ...(homepage !== undefined ? { homepage } : {}),
    ...(license !== undefined ? { license } : {}),
    core: { min: core['min'], ...(coreMax !== undefined ? { max: coreMax } : {}) },
    contract,
    modes,
    theme,
    ...(icons !== undefined ? { icons } : {}),
    ...(vectors !== undefined ? { vectors } : {}),
    ...(rawCss !== undefined ? { raw_css: rawCss } : {}),
    touches,
    ...(assets.length > 0 ? { assets } : {}),
    ...(preview !== undefined ? { preview } : {}),
    ...(appIcon !== undefined ? { app_icon: appIcon } : {}),
  };
}

/** Validates a `.prometheon-theme-pack.json` object into a typed `ThemePackFile` without unsafe casts. */
export function parseThemePackFileJson(raw: unknown): ThemePackFile | null {
  if (!isRecord(raw)) return null;
  const manifest = parseManifest(raw['manifest']);
  const theme = toJsonRecord(raw['theme']);
  if (manifest === null || theme === null) return null;
  const icons = raw['icons'] == null ? undefined : toJsonRecord(raw['icons']);
  if (raw['icons'] != null && icons === null) return null;
  const vectors = raw['vectors'] == null ? undefined : toJsonRecord(raw['vectors']);
  if (raw['vectors'] != null && vectors === null) return null;
  const rawCss = typeof raw['raw_css'] === 'string' ? raw['raw_css'] : undefined;
  let assets: { [key in string]: string } | undefined;
  if (raw['assets'] != null) {
    if (!isRecord(raw['assets'])) return null;
    const entries: [string, string][] = [];
    for (const [k, v] of Object.entries(raw['assets'])) {
      if (typeof v !== 'string') return null;
      entries.push([k, v]);
    }
    assets = Object.fromEntries(entries);
  }
  return {
    manifest,
    theme,
    ...(icons !== undefined ? { icons } : {}),
    ...(vectors !== undefined ? { vectors } : {}),
    ...(rawCss !== undefined ? { raw_css: rawCss } : {}),
    ...(assets !== undefined ? { assets } : {}),
  };
}

const GITHUB_FULL_URL_RE = /^https?:\/\/(?:(?:www\.)?github\.com|raw\.githubusercontent\.com)\/\S+$/iu;
const GITHUB_HOST_ONLY_RE = /^(?:(?:www\.)?github\.com|raw\.githubusercontent\.com)\/\S+$/iu;
const GITHUB_SHORTHAND_RE = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9._-]+$/u;

function normalizeGitHubUrl(raw: string): string {
  const withHttps = /^https?:\/\//i.test(raw)
    ? raw.replace(/^http:\/\//i, 'https://')
    : `https://${raw}`;
  return withHttps.replace(/^https:\/\/www\.github\.com\//i, 'https://github.com/');
}

/**
 * Resolves a typed or pasted location into a one-link GitHub source, a local `.json` pack file,
 * or a local folder path without misclassifying POSIX/Windows paths or relative `.json` files.
 */
export function resolveThemeInstallSource(rawInput: string): ThemeInstallSource {
  const trimmed = rawInput.trim();
  if (GITHUB_FULL_URL_RE.test(trimmed) || GITHUB_HOST_ONLY_RE.test(trimmed)) {
    return { kind: 'github', url: normalizeGitHubUrl(trimmed) };
  }
  if (GITHUB_SHORTHAND_RE.test(trimmed) && !/\.json$/i.test(trimmed)) {
    return { kind: 'github', url: `https://github.com/${trimmed}` };
  }
  return /\.json$/i.test(trimmed)
    ? { kind: 'file', path: trimmed }
    : { kind: 'folder', path: trimmed };
}

export function formatThemeModes(modes: readonly ThemePackMode[], t: TranslateFn): string {
  const hasLight = modes.includes('light');
  const hasDark = modes.includes('dark');
  if (hasLight && hasDark) return t('themes.modes.both');
  if (hasDark) return t('themes.modes.dark');
  return t('themes.modes.light');
}

function formatTouchesList(touches: readonly ThemePackTouch[], t: TranslateFn): string {
  return touches.map((touch) => t(`themes.touch.${touch}`)).join(', ');
}

function formatChangesLine(touches: readonly ThemePackTouch[], t: TranslateFn): string | null {
  const visible = touches.filter((touch) => touch !== 'raw_css');
  if (visible.length === 0) return null;
  const hasSound = visible.includes('sounds');
  const hasLook = visible.some((touch) => touch !== 'sounds');
  const list = formatTouchesList(visible, t);
  if (hasLook && hasSound) return t('themes.notice.changesLookAndSound', { touches: list });
  if (hasSound) return t('themes.notice.changesSound', { touches: list });
  return t('themes.notice.changesLook', { touches: list });
}

function formatCompatibility(compat: ExtensionCompatibility, t: TranslateFn): string | null {
  switch (compat.status) {
    case 'compatible':
      return null;
    case 'outdated':
      return t('themes.compat.outdated', { max: compat.max, core: compat.core });
    case 'needs_newer_core':
      return t('themes.compat.needs_newer_core', { min: compat.min, core: compat.core });
    case 'unsupported_schema_version':
      return t('themes.compat.unsupported_schema_version', { schema_version: compat.schema_version });
    default:
      return compat satisfies never;
  }
}

function formatFailureReason(failure: ThemePackFailure, t: TranslateFn): string {
  if (failure.refusal !== null) return formatThemeRefusal(failure.refusal, t);
  return t('themes.refusal.nothing_to_use');
}

function canInstallPreview(preview: ThemePackPreview): boolean {
  return preview.compatibility.status === 'compatible' || preview.compatibility.status === 'outdated';
}

export interface ThemeInstallBodyProps {
  readonly open: boolean;
  readonly client: ThemesApiClient;
  readonly onCancel: () => void;
  readonly onInstalled: (pack: InstalledThemePack) => void;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
}

/**
 * Locked body of the theme install dialog (§4.3, §4.5, §6.8): picks a folder or single-file pack,
 * previews the locked notice, report and `<ThemeSpecimen>` without writing anything, starts focus
 * on Cancel, and arms Install/Update late (800 ms, keyed by `notice_hash`).
 */
export function ThemeInstallBody(props: ThemeInstallBodyProps): ReactElement {
  const { open, client, onCancel, onInstalled, onBrowseDirectory } = props;
  const previewInProgress = useThemePackStore((s) => s.preview);
  const previewing = useThemePackStore((s) => s.previewing);
  const storeFailure = useThemePackStore((s) => s.failure);
  const rawCssSwitchOn = useAppSettingsStore((s) => s.settings.appearance?.raw_theme_css === true);
  const { t } = useI18n();

  const [location, setLocation] = useState<string>('');
  const [pickingFolder, setPickingFolder] = useState<boolean>(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const [installing, setInstalling] = useState<boolean>(false);
  const [failedStage, setFailedStage] = useState<'preview' | 'install'>('preview');
  const [consentedHash, setConsentedHash] = useState<string | null>(null);

  const rootRef = useRef<HTMLDivElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const preview = previewInProgress?.preview ?? null;
  const installable = preview !== null && canInstallPreview(preview);
  const rawCssNoticeHash = preview?.notice.raw_css?.notice_hash ?? null;
  const rawCssConsent = open && rawCssNoticeHash !== null && consentedHash === rawCssNoticeHash;

  // Return focus to Cancel when a preview completes so focus never lands on Install (§4.3).
  useLayoutEffect(() => {
    if (previewing) return;
    const root = rootRef.current;
    const active = document.activeElement;
    if (
      active === null ||
      active === document.body ||
      active === root?.querySelector('[data-testid="theme-install-confirm"]')
    ) {
      root?.querySelector<HTMLElement>('[data-testid="theme-install-cancel"]')?.focus();
    }
  }, [previewing]);

  const armKey = open && installable && preview !== null ? preview.notice.notice_hash : null;
  const { guard } = useArmedConfirm(armKey);

  const startPreview = (source: ThemeInstallSource): void => {
    setLocalError(null);
    setFailedStage('preview');
    void useThemePackStore.getState().startPreview(client, source);
  };

  const handleTypedPreview = (): void => {
    const trimmed = location.trim();
    if (trimmed.length === 0) return;
    startPreview(resolveThemeInstallSource(trimmed));
  };

  const handleFileChange = async (event: ChangeEvent<HTMLInputElement>): Promise<void> => {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (file === undefined) return;
    setLocalError(null);
    setLocation(file.name);
    try {
      const text = await file.text();
      const parsed: unknown = JSON.parse(text);
      const pack = parseThemePackFileJson(parsed);
      if (pack === null) {
        useThemePackStore.getState().cancelPreview();
        setLocalError(
          t('themes.install.readFailed', {
            reason: t('themes.refusal.unreadable', { detail: file.name }),
          }),
        );
        return;
      }
      startPreview({ kind: 'inline', pack });
    } catch {
      useThemePackStore.getState().cancelPreview();
      setLocalError(
        t('themes.install.readFailed', {
          reason: t('themes.refusal.unreadable', { detail: file.name }),
        }),
      );
    }
  };

  const handleInstall = async (): Promise<void> => {
    if (!installable || preview === null || installing) return;
    const isUpdate = preview.replaces_version != null;
    setInstalling(true);
    setLocalError(null);
    setFailedStage('install');
    try {
      const installed = await useThemePackStore.getState().installPreview(client, {
        rawCssConsent: rawCssSwitchOn && rawCssConsent,
      });
      announce(
        t(isUpdate ? 'themes.install.updated' : 'themes.install.installed', {
          name: installed.manifest.name,
          version: installed.manifest.version,
        }),
      );
      onInstalled(installed);
    } catch {
      // Clear the stale preview so the footer returns to previewing (e.g. after notice_not_confirmed),
      // while preserving the typed refusal in `failure` for `theme-install-error`.
      const failure = useThemePackStore.getState().failure;
      useThemePackStore.getState().cancelPreview();
      useThemePackStore.setState({ failure });
    } finally {
      setInstalling(false);
    }
  };

  const errorMessage = localError ?? (
    storeFailure !== null
      ? t(failedStage === 'install' ? 'themes.install.failed' : 'themes.install.readFailed', {
          reason: formatFailureReason(storeFailure, t),
        })
      : null
  );

  const noticeBlock = preview !== null ? (() => {
    const { notice, compatibility, report } = preview;
    const isUpdate = preview.replaces_version != null;
    const updateLines: string[] = [];
    if (isUpdate && preview.replaces_version != null) {
      updateLines.push(t('themes.notice.updateFrom', { from: preview.replaces_version, to: notice.version }));
    }
    if (preview.new_touches != null && preview.new_touches.length > 0) {
      updateLines.push(t('themes.notice.newTouches', { touches: formatTouchesList(preview.new_touches, t) }));
    }
    if (preview.replaces_author != null && preview.replaces_author !== notice.author) {
      updateLines.push(t('themes.notice.authorChanged', { from: preview.replaces_author, to: notice.author }));
    }
    if (preview.unchanged === true) {
      updateLines.push(t('themes.notice.unchanged'));
    }

    const summaryLines: string[] = [];
    const changesLine = formatChangesLine(notice.touches, t);
    if (changesLine !== null) summaryLines.push(changesLine);
    summaryLines.push(t('themes.notice.data'));
    summaryLines.push(t('themes.notice.escape', { keys: formatSafeThemeKeys() }));
    summaryLines.push(t('themes.notice.worksIn', { modes: formatThemeModes(notice.modes, t) }));
    if (notice.ignored > 0) {
      summaryLines.push(
        t(notice.ignored === 1 ? 'themes.notice.ignored.one' : 'themes.notice.ignored.other', { n: notice.ignored }),
      );
    }
    const compatNote = formatCompatibility(compatibility, t);
    const hasRawCss = notice.raw_css != null || report.raw_css != null;
    const rawCssBytes = notice.raw_css?.bytes ?? report.raw_css?.bytes ?? 0;
    return (
      <PackNotice
        testId="theme-install-notice"
        title={t(isUpdate ? 'themes.notice.titleUpdate' : 'themes.notice.title', { name: notice.name })}
        authorLine={t('themes.notice.author', { author: notice.author })}
        updateLines={updateLines}
        summaryLines={summaryLines}
      >
        {hasRawCss ? (
          <RawCssNoticeBlock
            switchOn={rawCssSwitchOn && notice.raw_css != null}
            packName={notice.name}
            bytes={rawCssBytes}
            css={notice.raw_css?.css ?? null}
            consented={rawCssConsent}
            onConsentChange={(next): void => { setConsentedHash(next ? rawCssNoticeHash : null); }}
            armKey={open && notice.raw_css != null ? notice.raw_css.notice_hash : null}
            testId="theme-install-raw-css"
          />
        ) : null}
        {compatNote !== null ? (
          <p
            data-testid="theme-install-compatibility"
            className={installable ? 'text-status-warning' : 'font-medium text-status-error'}
          >
            {compatNote}
          </p>
        ) : null}
      </PackNotice>
    );
  })() : null;

  return (
    <Protected level="locked">
      <div ref={rootRef} className="flex min-h-0 flex-1 flex-col">
        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-2">
              <Input
                value={location}
                placeholder={t('themes.install.githubPlaceholder')}
                ariaLabel={t('themes.install.title')}
                testId="theme-install-path"
                className="min-w-48 flex-1"
                onChange={(e): void => {
                  setLocation(e.currentTarget.value);
                  setLocalError(null);
                  useThemePackStore.getState().cancelPreview();
                }}
                onKeyDown={(e): void => {
                  if (e.key === 'Enter' && !previewing && !installing && location.trim().length > 0) {
                    e.preventDefault();
                    handleTypedPreview();
                  }
                }}
              />
              {onBrowseDirectory !== undefined ? (
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  testId="theme-install-choose-folder"
                  disabled={previewing || installing}
                  onClick={(): void => { setPickingFolder(true); }}
                >
                  <Icon name="folder-open" aria-hidden="true" className="size-3.5 shrink-0" />
                  <span>{t('themes.install.pickFolder')}</span>
                </Button>
              ) : null}
              <Button
                type="button"
                variant="secondary"
                size="sm"
                testId="theme-install-choose-file"
                disabled={previewing || installing}
                onClick={(): void => { fileInputRef.current?.click(); }}
              >
                <Icon name="file-up" aria-hidden="true" className="size-3.5 shrink-0" />
                <span>{t('themes.install.pickFile')}</span>
              </Button>
              <input
                ref={fileInputRef}
                type="file"
                accept=".json,.prometheon-theme-pack.json,application/json"
                aria-label={t('themes.install.pickFile')}
                data-testid="theme-install-file-input"
                {...part('field')}
                className="sr-only"
                onChange={(e): void => { void handleFileChange(e); }}
              />
            </div>
            <p className="text-xs text-muted-foreground">{t('themes.install.githubHint')}</p>
          </div>

          {previewing ? (
            <p role="status" data-testid="theme-install-reading" className="text-xs text-muted-foreground">
              {t('themes.install.reading')}
            </p>
          ) : null}

          {errorMessage !== null ? (
            <div
              role="alert"
              data-testid="theme-install-error"
              {...part('alert', { tone: 'danger' })}
              className="rounded-md border border-status-error/40 bg-status-error/10 px-3 py-2 text-xs text-status-error"
            >
              {errorMessage}
            </div>
          ) : null}

          {preview !== null ? (
            <div className="space-y-4" data-testid="theme-install-preview">
              {noticeBlock}

              <section
                data-testid="theme-install-report"
                {...part('well')}
                className="space-y-2.5 rounded-lg border border-border bg-card p-4 text-xs text-foreground"
              >
                <h3 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                  {t('themes.report.title')}
                </h3>
                {preview.report.applied.length > 0 ? (
                  <ul className="space-y-1 tabular-nums" data-testid="theme-install-report-applied">
                    {preview.report.applied.map((item) => (
                      <li key={item.layer}>
                        {t(item.applied === 1 ? 'themes.report.applied.one' : 'themes.report.applied.other', {
                          layer: t(`themes.touch.${item.layer}`),
                          n: item.applied,
                        })}
                      </li>
                    ))}
                  </ul>
                ) : null}
                {preview.report.unknown > 0 ? (
                  <p className="text-muted-foreground" data-testid="theme-install-report-unknown">
                    {t(preview.report.unknown === 1 ? 'themes.report.unknown.one' : 'themes.report.unknown.other', {
                      n: preview.report.unknown,
                    })}
                  </p>
                ) : null}
                {preview.report.aliased > 0 ? (
                  <p className="text-muted-foreground" data-testid="theme-install-report-aliased">
                    {t(preview.report.aliased === 1 ? 'themes.report.aliased.one' : 'themes.report.aliased.other', {
                      n: preview.report.aliased,
                    })}
                  </p>
                ) : null}
                {preview.report.raw_css != null ? (
                  <p className="text-muted-foreground" data-testid="theme-install-report-raw-css">
                    {t(preview.report.raw_css.used ? 'themes.report.rawCssUsed' : 'themes.report.rawCssUnused', {
                      size: formatByteSize(preview.report.raw_css.bytes, t),
                    })}
                  </p>
                ) : null}
                {preview.report.assets.length > 0 ? (
                  <div className="space-y-1 pt-1" data-testid="theme-install-report-assets">
                    <h4 className="font-medium text-foreground">{t('themes.report.files')}</h4>
                    <ul className="space-y-0.5 tabular-nums text-muted-foreground">
                      {preview.report.assets.map((asset) => (
                        <li key={asset.id}>
                          {t('themes.report.file', {
                            id: asset.id,
                            kind: t(`themes.assetKind.${asset.kind}`),
                            size: formatByteSize(asset.bytes, t),
                          })}
                        </li>
                      ))}
                    </ul>
                  </div>
                ) : null}
                {preview.report.contrast.length > 0 || (preview.report.advisories?.length ?? 0) > 0 ? (
                  <div className="space-y-1 pt-1" data-testid="theme-install-report-contrast">
                    <h4 className="font-medium text-foreground">{t('themes.report.contrast')}</h4>
                    <ul className="space-y-0.5 tabular-nums text-muted-foreground">
                      {preview.report.contrast.slice(0, 6).map((pair, idx) => (
                        <li key={`c-${idx}-${pair.mode}-${pair.color}-${pair.surface}`}>
                          {pair.part != null
                            ? t('themes.report.pairPart', {
                                color: pair.color,
                                surface: pair.surface,
                                part: pair.part,
                                mode: t(`themes.mode.${pair.mode}`),
                                ratio: pair.ratio.toFixed(2),
                                floor: pair.floor.toFixed(1),
                              })
                            : t('themes.report.pair', {
                                color: pair.color,
                                surface: pair.surface,
                                mode: t(`themes.mode.${pair.mode}`),
                                ratio: pair.ratio.toFixed(2),
                                floor: pair.floor.toFixed(1),
                              })}
                        </li>
                      ))}
                      {(preview.report.advisories ?? []).map((adv, idx) => (
                        <li key={`a-${idx}-${adv.mode}-${adv.color}-${adv.surface}`} className="text-status-warning">
                          {t('themes.report.advisory', {
                            color: adv.color,
                            surface: adv.surface,
                            mode: t(`themes.mode.${adv.mode}`),
                            ratio: adv.ratio.toFixed(2),
                            floor: adv.floor.toFixed(1),
                          })}
                        </li>
                      ))}
                    </ul>
                  </div>
                ) : null}
              </section>

              {preview.compiled != null ? (
                <ThemeSpecimen
                  pack={preview.compiled}
                  resolveAsset={client.address}
                  testId="theme-install-specimen"
                />
              ) : null}
            </div>
          ) : null}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            testId="theme-install-cancel"
            autoFocus
            onClick={(): void => {
              useThemePackStore.getState().cancelPreview();
              onCancel();
            }}
          >
            {t('themes.notice.cancel')}
          </Button>
          {preview === null ? (
            <Button
              type="button"
              variant="primary"
              size="sm"
              testId="theme-install-preview-button"
              disabled={previewing || location.trim().length === 0}
              onClick={handleTypedPreview}
            >
              {t('themes.install.title')}
            </Button>
          ) : installable ? (
            <Button
              type="button"
              variant="primary"
              size="sm"
              testId="theme-install-confirm"
              disabled={installing}
              onClick={(event): void => {
                guard((_press: typeof event): void => {
                  void handleInstall();
                })(event);
              }}
            >
              {installing
                ? t('themes.notice.installing')
                : preview.replaces_version != null
                  ? t('themes.notice.update')
                  : t('themes.notice.install')}
            </Button>
          ) : null}
        </DialogFooter>

        {onBrowseDirectory !== undefined ? (
          <FolderPickerModal
            isOpen={pickingFolder}
            title={t('themes.install.pickFolder')}
            onBrowse={onBrowseDirectory}
            onClose={(): void => { setPickingFolder(false); }}
            onSelect={(path): void => {
              setPickingFolder(false);
              setLocation(path);
              startPreview({ kind: 'folder', path });
            }}
          />
        ) : null}
      </div>
    </Protected>
  );
}

export interface ThemeInstallDialogProps {
  readonly open: boolean;
  readonly client: ThemesApiClient;
  readonly onOpenChange: (open: boolean) => void;
  readonly onInstalled: (pack: InstalledThemePack) => void;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
}

/**
 * Locked theme-install modal (§4.3, §4.5, §6.8): wraps the whole dialog panel in
 * `<Protected level="locked">` so the notice, report, specimen host and armed confirm button
 * always wear the built-in theme.
 */
export function ThemeInstallDialog(props: ThemeInstallDialogProps): ReactElement {
  const { open, client, onOpenChange, onInstalled, onBrowseDirectory } = props;
  const { t } = useI18n();

  const handleOpenChange = (nextOpen: boolean): void => {
    if (!nextOpen) useThemePackStore.getState().cancelPreview();
    onOpenChange(nextOpen);
  };

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <Protected level="locked" as="div">
        <DialogContent testId="theme-install-dialog" className="max-w-4xl">
          <DialogHeader>
            <DialogTitle>{t('themes.install.title')}</DialogTitle>
          </DialogHeader>
          <ThemeInstallBody
            open={open}
            client={client}
            onCancel={(): void => { handleOpenChange(false); }}
            onInstalled={(pack): void => {
              onInstalled(pack);
              onOpenChange(false);
            }}
            onBrowseDirectory={onBrowseDirectory}
          />
        </DialogContent>
      </Protected>
    </Dialog>
  );
}
