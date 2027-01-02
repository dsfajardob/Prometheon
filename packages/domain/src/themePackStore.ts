import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  CompiledThemePack, InstalledThemePack, ThemePackId, ThemePackPreview, ThemePackRefusal, ThemeRawCssConsentRequest,
  ThemesListResponse,
} from '@prometheon/contracts';
import { ThemesApiError } from './themesApiClient';
import type { ThemeInstallSource, ThemesApiClient } from './themesApiClient';

/** Why a theme call failed: the refusal the app words itself, or the plain detail when there is none. */
export interface ThemePackFailure {
  readonly refusal: ThemePackRefusal | null;
  readonly detail: string;
}

/** A pack being looked at before install: the source the user picked and what the daemon made of it. */
export interface ThemePreviewInProgress {
  readonly source: ThemeInstallSource;
  readonly preview: ThemePackPreview;
}

export interface ThemeInstallOptions {
  /** The user ticked the raw CSS block of the notice: its hash is sent as the consent. */
  readonly rawCssConsent?: boolean | undefined;
}

export interface ThemePackStoreState {
  /** `GET /api/themes` as last read; null until the first answer. */
  readonly list: ThemesListResponse | null;
  readonly listError: string | null;
  /** The preview the install dialog shows. Nothing is written while it is here. */
  readonly preview: ThemePreviewInProgress | null;
  /** A preview request is on its way. */
  readonly previewing: boolean;
  /** Why the last preview or install failed; cleared when the next one starts. */
  readonly failure: ThemePackFailure | null;
  /** The compiled theme the app wears; null is the built-in look. */
  readonly active: CompiledThemePack | null;
  /** Why the pack asked for in `syncActive` is not worn: not installed, or no longer usable. */
  readonly activeFailure: ThemePackFailure | null;
  /** Reads the list; an answer that is not the latest request's is dropped. */
  readonly refresh: (client: ThemesApiClient) => Promise<void>;
  /** Previews a source the user picked; a later preview or `cancelPreview` drops this one's answer. */
  readonly startPreview: (client: ThemesApiClient, source: ThemeInstallSource) => Promise<void>;
  readonly cancelPreview: () => void;
  /**
   * Installs the preview in progress with exactly what it showed: its source, its notice hash, `replace`
   * when it names an installed version, and the raw CSS consent when given. A refusal stays in `failure`
   * with the preview kept, and is thrown.
   */
  readonly installPreview: (client: ThemesApiClient, options?: ThemeInstallOptions) => Promise<InstalledThemePack>;
  /** Removes a pack and reads the list again; a removed pack that was worn leaves the built-in look. */
  readonly remove: (client: ThemesApiClient, id: ThemePackId) => Promise<void>;
  /** Records or withdraws a pack's raw CSS consent, then reads the list and the worn pack again. */
  readonly setRawCss: (client: ThemesApiClient, id: ThemePackId, request: ThemeRawCssConsentRequest) => Promise<InstalledThemePack>;
  /**
   * Wears the pack `id` names (null, or the built-in id, is the built-in look): asks the daemon for its
   * hash and fetches the compiled theme only when the hash, or whether its raw CSS is used, changed. A
   * pack that is gone or unusable leaves the built-in look, with the reason in `activeFailure`; a daemon
   * out of reach keeps the theme in hand and only records the failure.
   */
  readonly syncActive: (client: ThemesApiClient, id: ThemePackId | null) => Promise<void>;
}

function failureOf(err: unknown): ThemePackFailure {
  if (err instanceof ThemesApiError) return { refusal: err.refusal, detail: err.detail };
  return { refusal: null, detail: err instanceof Error ? err.message : String(err) };
}

/** The compiled theme in hand still matches the installed pack: same stylesheet, same raw CSS use. */
function upToDate(active: CompiledThemePack | null, pack: InstalledThemePack): boolean {
  return active !== null && active.id === pack.manifest.id && active.compiled_hash === pack.compiled_hash
    && (active.raw_css_path != null) === (pack.report.raw_css?.used === true);
}

let latestList = 0;
let latestPreview = 0;
let latestActive = 0;

export const useThemePackStore: UseBoundStore<StoreApi<ThemePackStoreState>> = create<ThemePackStoreState>((set, get) => {
  const wornId = (): ThemePackId | null => get().active?.id ?? null;
  return {
    list: null, listError: null, preview: null, previewing: false, failure: null, active: null, activeFailure: null,
    refresh: async (client) => {
      const request = ++latestList;
      try {
        const list = await client.list();
        if (request === latestList) set({ list, listError: null });
      } catch (err: unknown) {
        if (request === latestList) set({ listError: failureOf(err).detail });
      }
    },
    startPreview: async (client, source) => {
      const request = ++latestPreview;
      set({ preview: null, previewing: true, failure: null });
      try {
        const preview = await client.preview(source);
        if (request === latestPreview) set({ preview: { source, preview }, previewing: false });
      } catch (err: unknown) {
        if (request === latestPreview) set({ previewing: false, failure: failureOf(err) });
      }
    },
    cancelPreview: () => {
      latestPreview += 1;
      set({ preview: null, previewing: false, failure: null });
    },
    installPreview: async (client, options) => {
      const current = get().preview;
      if (current === null) throw new Error('There is no theme preview to install.');
      const { source, preview } = current;
      const rawCssHash = options?.rawCssConsent === true ? preview.notice.raw_css?.notice_hash : undefined;
      set({ failure: null });
      let installed: InstalledThemePack;
      try {
        installed = await client.install({
          source, confirmed_notice_hash: preview.notice.notice_hash,
          ...(preview.replaces_version != null ? { replace: true } : {}),
          ...(rawCssHash !== undefined ? { confirmed_raw_css_notice_hash: rawCssHash } : {}),
        });
      } catch (err: unknown) {
        set({ failure: failureOf(err) });
        throw err;
      }
      latestPreview += 1;
      set({ preview: null, previewing: false });
      await get().refresh(client);
      // A worn pack installed again shows its new look at once.
      if (wornId() === installed.manifest.id) await get().syncActive(client, installed.manifest.id);
      return installed;
    },
    remove: async (client, id) => {
      await client.remove(id);
      if (wornId() === id) {
        latestActive += 1;
        set({ active: null, activeFailure: null });
      }
      await get().refresh(client);
    },
    setRawCss: async (client, id, request) => {
      const pack = await client.setRawCss(id, request);
      await get().refresh(client);
      if (wornId() === id) await get().syncActive(client, id);
      return pack;
    },
    syncActive: async (client, id) => {
      const request = ++latestActive;
      if (id === null || id === get().list?.builtin.id) {
        set({ active: null, activeFailure: null });
        return;
      }
      try {
        const pack = await client.get(id);
        if (request !== latestActive) return;
        if (pack.unusable != null || pack.compiled_hash == null) {
          set({ active: null, activeFailure: { refusal: pack.unusable ?? null, detail: 'This theme cannot be used.' } });
          return;
        }
        if (upToDate(get().active, pack)) {
          set({ activeFailure: null });
          return;
        }
        const compiled = await client.compiled(id);
        if (request === latestActive) set({ active: compiled, activeFailure: null });
      } catch (err: unknown) {
        if (request !== latestActive) return;
        // A refusal (the pack is gone) ends the theme; a daemon out of reach keeps the look in hand.
        const failure = failureOf(err);
        set(failure.refusal !== null ? { active: null, activeFailure: failure } : { activeFailure: failure });
      }
    },
  };
});
