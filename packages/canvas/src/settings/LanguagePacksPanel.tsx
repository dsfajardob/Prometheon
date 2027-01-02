import { createContext, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { Context, ReactElement } from 'react';
import type { BrowseDirectoryResponse, InstalledLanguagePack, LanguagePackPreview, LanguagePackSource, LanguagesListResponse } from '@prometheon/contracts';
import { LanguagesApiError, createLanguagesApiClient, isUsableLanguagePack, parseLanguagePackFile, useLanguagesStore } from '@prometheon/domain';
import type { LanguagesApiClient } from '@prometheon/domain';
import {
  ActionMenu, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Button,
  DropdownMenuItem, ENGLISH, ENGLISH_NAME, FolderPickerModal, LanguagePicker, SectionHeading, announce, getLanguagePack, getLocale,
  part, setLanguagePack, setLocale, translate, useI18n,
} from '@prometheon/ui';
import type { LanguageChoice, Locale, SettingRowControlProps, UseI18nResult } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { PackNotice } from './PackNotice';
import { SettingsClientsContext } from './settingsClientsContext';

type T = UseI18nResult['t'];

/** A single-file pack's cap, as the daemon's install route takes it (`LANGUAGE_PACK_FILE_MAX_BYTES`). */
const PACK_FILE_MAX_BYTES = 3 * 1024 * 1024;

/** The languages client; the daemon's own while a worker client exists, unless one is given (tests). */
export const LanguagesClientContext: Context<LanguagesApiClient | null> = createContext<LanguagesApiClient | null>(null);

export function useLanguagesClient(): LanguagesApiClient | null {
  const given = useContext(LanguagesClientContext);
  const { workerClient } = useContext(SettingsClientsContext);
  return useMemo(() => given ?? (workerClient == null ? null : createLanguagesApiClient(resolveApiBaseUrl())), [given, workerClient]);
}

/** A language route's refusal in the app's words; anything else as it was thrown. */
export function languageErrorSentence(err: unknown, t: T): string {
  const refusal = err instanceof LanguagesApiError ? err.refusal : null;
  if (refusal === null) return err instanceof Error ? err.message : String(err);
  switch (refusal.code) {
    case 'unreadable': return `${t('language.refusal.unreadable')} ${refusal.detail}`;
    case 'unsafe_tag': return t('language.refusal.unsafe_tag', { tag: refusal.tag });
    case 'builtin_language': return t('language.refusal.builtin_language');
    case 'unsupported_schema_version': return t('language.refusal.unsupported_schema_version');
    case 'invalid_manifest': return t('language.refusal.invalid_manifest', { field: refusal.field });
    case 'needs_newer_core': return t('language.refusal.needs_newer_core', { min: refusal.min, core: refusal.core });
    case 'manifest_too_large':
    case 'catalog_too_large':
    case 'pack_file_too_large':
    case 'too_many_keys': return t('language.refusal.too_large');
    case 'invalid_key':
    case 'message_too_long':
    case 'control_character': return t('language.refusal.invalid_message', { key: refusal.key });
    case 'nothing_to_use': return t('language.refusal.nothing_to_use');
    case 'secret_found': return t('language.refusal.secret_found', { location: refusal.location });
    case 'notice_not_confirmed': return t('language.refusal.notice_not_confirmed');
    case 'already_installed': return t('language.refusal.already_installed', { language: refusal.language });
    case 'not_installed': return t('language.refusal.not_installed', { language: refusal.language });
    case 'too_many_packs': return t('language.refusal.too_many_packs', { max: refusal.max });
    default: return refusal satisfies never;
  }
}

/** Why a pack cannot be chosen, or what to know before; nothing for a pack that fits this version. */
export function languagePackNote(pack: InstalledLanguagePack, t: T): string | undefined {
  if (pack.unusable_reason != null) return t('language.packs.unusable');
  const compatibility = pack.compatibility;
  switch (compatibility.status) {
    case 'compatible': return undefined;
    case 'outdated': return t('language.packs.outdated', { max: compatibility.max });
    case 'needs_newer_core': return t('language.packs.needsNewerCore', { min: compatibility.min });
    case 'unsupported_schema_version': return t('language.packs.unsupported');
    default: return compatibility satisfies never;
  }
}

/**
 * English, then the installed packs under their own names; a pack this version cannot use is
 * listed and cannot be chosen. A saved tag with no pack is listed too, as not installed, so the
 * picker shows the choice that is kept while English is on screen.
 */
export function languageChoices(list: LanguagesListResponse | null, saved: Locale | null, t: T): readonly LanguageChoice[] {
  const held = getLanguagePack();
  const packs: readonly LanguageChoice[] = list === null
    ? (held === null ? [] : [{ tag: held.language, name: held.name, usable: true }])
    : list.installed.map((p) => ({ tag: p.manifest.language, name: p.manifest.name, usable: isUsableLanguagePack(p), note: languagePackNote(p, t) }));
  const choices: readonly LanguageChoice[] = [{ tag: ENGLISH, name: list?.builtin.name ?? ENGLISH_NAME, usable: true }, ...packs];
  return saved === null || choices.some((c) => c.tag === saved)
    ? choices
    : [...choices, { tag: saved, name: t('language.notInstalled', { tag: saved }), usable: false }];
}

export interface LanguageControlProps {
  readonly control: SettingRowControlProps;
  /** `locale.language` as saved, `null` when the app follows the browser. */
  readonly saved: Locale | null;
  readonly disabled: boolean;
  /** Saves the language just switched to as `locale.language`. */
  readonly onSave: (next: Locale) => void;
}

/** The Language row's picker: a pack's words are fetched first, so the switch shows at once with no English in between. */
export function LanguageControl(props: LanguageControlProps): ReactElement {
  const { control, saved, disabled, onSave } = props;
  const client = useLanguagesClient();
  const list = useLanguagesStore((s) => s.list);
  const { locale, t } = useI18n();
  const [error, setError] = useState<string | null>(null);
  const latest = useRef<number>(0);
  const choices = languageChoices(list, saved, t);
  const choose = async (tag: Locale): Promise<void> => {
    latest.current += 1;
    const mine = latest.current;
    setError(null);
    if (tag !== ENGLISH) {
      if (client === null) return;
      try {
        const catalog = await client.catalog(tag);
        if (mine !== latest.current) return;
        setLanguagePack(catalog);
      } catch (err: unknown) {
        if (mine === latest.current) setError(languageErrorSentence(err, t));
        return;
      }
    }
    setLocale(tag);
    announce(translate(getLocale(), 'language.changed', { language: choices.find((c) => c.tag === tag)?.name ?? tag }));
    onSave(tag);
  };
  return (
    <div className="flex flex-col items-end gap-1">
      <LanguagePicker
        {...control} languages={choices} value={saved ?? locale} disabled={disabled} testId="settings-language-select"
        onChange={(next): void => { void choose(next); }}
      />
      {error !== null ? <p role="alert" className="max-w-64 text-xs text-destructive" data-testid="settings-language-error">{error}</p> : null}
    </div>
  );
}

type Pending = { readonly source: LanguagePackSource; readonly preview: LanguagePackPreview };

/** What the notice reports of a pack against this version, before anything is written. */
function NoticeReport(props: { readonly preview: LanguagePackPreview }): ReactElement {
  const { report, compatibility, replaces_version: replaces, unchanged } = props.preview;
  const { t } = useI18n();
  const line = ((): string | null => {
    switch (compatibility.status) {
      case 'compatible': return null;
      case 'outdated': return t('language.notice.outdated', { max: compatibility.max });
      case 'needs_newer_core': return t('language.notice.needsNewerCore', { min: compatibility.min, core: compatibility.core });
      case 'unsupported_schema_version': return t('language.notice.unsupported');
      default: return compatibility satisfies never;
    }
  })();
  return (
    <>
      <p>{t('language.notice.data')}</p>
      <p className="tabular-nums" data-testid="language-notice-counts">{t('language.notice.report', { translated: report.translated, total: report.english_keys })}</p>
      {report.unknown > 0 ? <p className="tabular-nums">{t('language.notice.unknown', { n: report.unknown })}</p> : null}
      {line !== null ? <p data-testid="language-notice-compatibility">{line}</p> : null}
      {unchanged === true ? <p data-testid="language-notice-unchanged">{t('language.notice.unchanged')}</p>
        : replaces != null ? <p className="tabular-nums">{t('language.notice.replaces', { version: replaces })}</p> : null}
    </>
  );
}

export interface LanguagePacksPanelProps {
  /** The host folder browser; without one a pack installs only from its single file. */
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
}

/** Settings → Personal → Language packs: the installed packs, install from a folder or a file, and remove. */
export function LanguagePacksPanel(props: LanguagePacksPanelProps): ReactElement {
  const { onBrowseDirectory } = props;
  const client = useLanguagesClient();
  const list = useLanguagesStore((s) => s.list);
  const error = useLanguagesStore((s) => s.error);
  const { locale, t } = useI18n();
  const [pending, setPending] = useState<Pending | null>(null);
  const [removing, setRemoving] = useState<InstalledLanguagePack | null>(null);
  const [picking, setPicking] = useState<boolean>(false);
  const [busy, setBusy] = useState<boolean>(false);
  const [message, setMessage] = useState<{ readonly error: boolean; readonly text: string } | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const latest = useRef<number>(0);
  useEffect((): void => { if (client !== null) void useLanguagesStore.getState().refresh(client); }, [client]);

  const failed = (err: unknown): void => { setMessage({ error: true, text: languageErrorSentence(err, t) }); };
  /** Only the latest pick's preview is shown; nothing is written until Install. */
  const look = async (source: LanguagePackSource): Promise<void> => {
    if (client === null) return;
    latest.current += 1;
    const mine = latest.current;
    setMessage(null);
    setBusy(true);
    try {
      const preview = await client.preview(source);
      if (mine === latest.current) setPending({ source, preview });
    } catch (err: unknown) {
      if (mine === latest.current) failed(err);
    } finally {
      if (mine === latest.current) setBusy(false);
    }
  };
  const pickFile = async (file: File): Promise<void> => {
    if (file.size > PACK_FILE_MAX_BYTES) { setMessage({ error: true, text: t('language.error.tooLarge') }); return; }
    let source: LanguagePackSource;
    try {
      source = { kind: 'inline', pack: parseLanguagePackFile(JSON.parse(await file.text())) };
    } catch {
      setMessage({ error: true, text: t('language.error.notAPack') });
      return;
    }
    await look(source);
  };
  const install = async (): Promise<void> => {
    if (client === null || pending === null) return;
    const { source, preview } = pending;
    setBusy(true);
    try {
      await client.install({ source, confirmed_notice_hash: preview.notice.notice_hash, replace: preview.replaces_version != null });
      setMessage({ error: false, text: t('language.packs.installed', { name: preview.manifest.name }) });
      await useLanguagesStore.getState().refresh(client);
    } catch (err: unknown) {
      failed(err);
    } finally {
      setPending(null);
      setBusy(false);
    }
  };
  const remove = async (pack: InstalledLanguagePack): Promise<void> => {
    if (client === null) return;
    const { language, name } = pack.manifest;
    setBusy(true);
    try {
      await client.remove(language);
      // The language in use reads in English at once; the saved tag stays.
      if (getLanguagePack()?.language === language) setLanguagePack(null);
      setMessage({ error: false, text: t('language.packs.removed', { name }) });
      await useLanguagesStore.getState().refresh(client);
    } catch (err: unknown) {
      failed(err);
    } finally {
      setRemoving(null);
      setBusy(false);
    }
  };

  const preview = pending?.preview ?? null;
  const installable = preview !== null && preview.unchanged !== true
    && (preview.compatibility.status === 'compatible' || preview.compatibility.status === 'outdated');
  const actions = (
    <div className="flex items-center gap-2">
      {onBrowseDirectory !== undefined ? (
        <Button variant="secondary" size="sm" testId="language-packs-choose-folder" disabled={client === null || busy} onClick={(): void => { setPicking(true); }}>
          {t('language.packs.chooseFolder')}
        </Button>
      ) : null}
      <Button variant="secondary" size="sm" testId="language-packs-choose-file" disabled={client === null || busy} onClick={(): void => { fileInput.current?.click(); }}>
        {t('language.packs.chooseFile')}
      </Button>
    </div>
  );
  return (
    <section className="mt-4 flex flex-col" data-testid="language-packs">
      <SectionHeading title={t('language.packs.title')} hint={t('language.packs.intro')} actions={actions} />
      {message !== null ? (
        <p role={message.error ? 'alert' : 'status'} className={`py-1 text-xs ${message.error ? 'text-destructive' : 'text-muted-foreground'}`} data-testid="language-packs-message">{message.text}</p>
      ) : null}
      {error !== null && list === null ? <p className="py-1 text-xs text-destructive" data-testid="language-packs-error">{error}</p> : null}
      {list !== null && list.installed.length === 0 ? <p className="py-3 text-sm text-muted-foreground" data-testid="language-packs-empty">{t('language.packs.empty')}</p> : null}
      <ul className="flex flex-col">
        {(list?.installed ?? []).map((pack) => {
          const { language, name, version, author } = pack.manifest;
          const note = languagePackNote(pack, t);
          return (
            <li key={language} data-testid={`language-pack-${language}`} className="flex items-start justify-between gap-6 py-3">
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium text-foreground">
                  <span lang={language}>{name}</span> <span className="font-mono text-xs font-normal text-muted-foreground">{language}</span>
                  {locale === language ? <span className="ml-2 text-xs font-normal text-muted-foreground" data-testid={`language-pack-in-use-${language}`}>{t('language.packs.inUse')}</span> : null}
                </p>
                <p className="text-xs text-muted-foreground tabular-nums">
                  {t('language.packs.meta', { version, author, translated: pack.report.translated, total: pack.report.english_keys })}
                </p>
                {note !== undefined ? <p className="text-xs text-muted-foreground" data-testid={`language-pack-note-${language}`}>{note}</p> : null}
              </div>
              <ActionMenu ariaLabel={t('project.moreActions', { name })} testId={`language-pack-menu-${language}`}>
                <DropdownMenuItem destructive disabled={busy} testId={`language-pack-remove-${language}`} onSelect={(): void => { setRemoving(pack); }}>
                  {t('language.packs.remove')}
                </DropdownMenuItem>
              </ActionMenu>
            </li>
          );
        })}
      </ul>
      <input
        {...part('field')}
        ref={fileInput} type="file" accept=".json,application/json" className="hidden" data-testid="language-packs-file"
        onChange={(e): void => {
          const file = e.currentTarget.files?.[0];
          e.currentTarget.value = '';
          if (file !== undefined) void pickFile(file);
        }}
      />
      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={picking} title={t('language.packs.pickFolder')} onBrowse={onBrowseDirectory} onClose={(): void => { setPicking(false); }}
          onSelect={(path): void => { setPicking(false); void look({ kind: 'folder', path }); }}
        />
      ) : null}
      <PackNotice
        open={preview !== null} onCancel={(): void => { setPending(null); }} testId="language-notice"
        kind={t('language.notice.kind')} name={preview?.notice.name ?? ''} version={preview?.notice.version ?? ''}
        identifier={preview?.notice.language} author={preview?.notice.author ?? null} notReviewed={t('language.notice.notReviewed')}
        report={preview !== null ? <NoticeReport preview={preview} /> : undefined}
        actions={(
          <>
            <Button variant="ghost" size="sm" testId="language-notice-cancel" onClick={(): void => { setPending(null); }}>{t('ui.common.cancel')}</Button>
            {installable ? (
              <Button variant="primary" size="sm" testId="language-notice-install" disabled={busy} onClick={(): void => { void install(); }}>{t('language.notice.install')}</Button>
            ) : null}
          </>
        )}
      />
      <AlertDialog open={removing !== null} onOpenChange={(open): void => { if (!open) setRemoving(null); }}>
        <AlertDialogContent testId="language-pack-remove-dialog">
          <AlertDialogHeader><AlertDialogTitle>{t('language.packs.removeTitle', { name: removing?.manifest.name ?? '' })}</AlertDialogTitle></AlertDialogHeader>
          <AlertDialogDescription>{t('language.packs.removeBody')}</AlertDialogDescription>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" testId="language-pack-remove-cancel" onClick={(): void => { setRemoving(null); }}>{t('ui.common.cancel')}</Button>
            <Button variant="destructive" size="sm" testId="language-pack-remove-confirm" disabled={busy} onClick={(): void => { if (removing !== null) void remove(removing); }}>
              {t('language.packs.remove')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
