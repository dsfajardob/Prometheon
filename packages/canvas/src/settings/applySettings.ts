import type {
  AppSettings,
  DateStyle,
  DensityPreference,
  HourCycle,
  InstalledLanguagePack,
  LanguagesListResponse,
  MotionPreference,
  StartPage,
  ThemePreference,
} from '@prometheon/contracts';
import { getLocalStorage, isUsableLanguagePack, useAppSettingsStore, useLanguagesStore, useNavigationStore } from '@prometheon/domain';
import type { LanguagesApiClient, WorkerApiClient } from '@prometheon/domain';
import {
  getLanguagePack,
  getStoredLocale,
  getStoredThemePreference,
  pickBrowserLanguage,
  setLanguagePack,
  setLocale,
  setThemePreference,
  subscribeTheme,
  syncThemeFromStorage,
} from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { setDateTimeFormat } from '../session/sessionFormatters';
import type { DateTimeFormat } from '../session/sessionFormatters';

/** The first-paint copy of the settings file; index.html reads density and motion from it too. */
export const PREFS_STORAGE_KEY = 'prometheon.prefs.v1';

/** What the app needs before the first settings load. The theme has its own copy. */
export interface PrefsCopy {
  readonly density?: DensityPreference | undefined;
  readonly motion?: MotionPreference | undefined;
  readonly start_page?: StartPage | undefined;
  readonly hour_cycle?: HourCycle | undefined;
  readonly date_style?: DateStyle | undefined;
}

type SettingsClient = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'>;

const DENSITIES: readonly DensityPreference[] = ['comfortable', 'compact'];
const MOTIONS: readonly MotionPreference[] = ['system', 'reduced'];
const START_PAGES: readonly StartPage[] = ['home', 'flows', 'builder', 'agents', 'library', 'watch', 'dashboard'];
const HOUR_CYCLES: readonly HourCycle[] = ['system', 'h24', 'h12'];
const DATE_STYLES: readonly DateStyle[] = ['system', 'day_month_year', 'month_day_year', 'iso'];

function pick<T extends string>(raw: object, key: string, values: readonly T[]): T | undefined {
  const value: unknown = key in raw ? Reflect.get(raw, key) : undefined;
  return values.find((v) => v === value);
}

export function readPrefsCopy(): PrefsCopy {
  let raw: unknown;
  try {
    raw = JSON.parse(getLocalStorage()?.getItem(PREFS_STORAGE_KEY) ?? '{}');
  } catch {
    return {};
  }
  if (typeof raw !== 'object' || raw === null) return {};
  return {
    density: pick(raw, 'density', DENSITIES),
    motion: pick(raw, 'motion', MOTIONS),
    start_page: pick(raw, 'start_page', START_PAGES),
    hour_cycle: pick(raw, 'hour_cycle', HOUR_CYCLES),
    date_style: pick(raw, 'date_style', DATE_STYLES),
  };
}

function writePrefsCopy(copy: PrefsCopy): void {
  try {
    getLocalStorage()?.setItem(PREFS_STORAGE_KEY, JSON.stringify(copy));
  } catch {
    // A full or blocked storage only costs the first-paint copy.
  }
}

/** `system`, the app default, follows the browser's locale; so does a value neither copy holds. */
function resolveDateTimeFormat(copy: PrefsCopy): DateTimeFormat {
  const hourCycle = (copy.hour_cycle ?? 'system') === 'system'
    ? (['h11', 'h12'].includes(new Intl.DateTimeFormat(undefined, { hour: 'numeric' }).resolvedOptions().hourCycle ?? '') ? 'h12' : 'h24')
    : copy.hour_cycle === 'h12' ? 'h12' : 'h24';
  if (copy.date_style !== undefined && copy.date_style !== 'system') {
    return { hourCycle, dateStyle: copy.date_style };
  }
  const order = new Intl.DateTimeFormat(undefined).formatToParts(new Date(2000, 11, 31)).map((p) => p.type);
  const dateStyle = order.indexOf('year') < order.indexOf('month')
    ? 'iso'
    : order.indexOf('month') < order.indexOf('day') ? 'month_day_year' : 'day_month_year';
  return { hourCycle, dateStyle };
}

function applyPrefsCopy(copy: PrefsCopy): void {
  const root = document.documentElement;
  if (copy.density !== undefined) root.dataset['density'] = copy.density;
  else delete root.dataset['density'];
  if (copy.motion !== undefined) root.dataset['motion'] = copy.motion;
  else delete root.dataset['motion'];
  setDateTimeFormat(resolveDateTimeFormat(copy));
}

/** A JS-driven animation's duration: 0 when motion is reduced here or by the system. */
export function motionDuration(ms: number): number {
  if (document.documentElement.dataset['motion'] === 'reduced') return 0;
  const systemReduces = typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  return systemReduces ? 0 : ms;
}

/** Before the values in force are known: each value the file holds replaces the copy's; a key it lacks keeps the copy's. */
function mergeFileIntoCopy(copy: PrefsCopy, file: AppSettings): PrefsCopy {
  return {
    density: file.appearance?.density ?? copy.density,
    motion: file.appearance?.motion ?? copy.motion,
    start_page: file.start_page ?? copy.start_page,
    hour_cycle: file.locale?.hour_cycle ?? copy.hour_cycle,
    date_style: file.locale?.date_style ?? copy.date_style,
  };
}

/** The file wins (D-067): a key it lacks takes the value in force, so a reset elsewhere shows here too (D-066). */
function fileOverEffective(file: AppSettings, effective: AppSettings | undefined): PrefsCopy {
  return {
    density: file.appearance?.density ?? effective?.appearance?.density ?? undefined,
    motion: file.appearance?.motion ?? effective?.appearance?.motion ?? undefined,
    start_page: file.start_page ?? effective?.start_page ?? undefined,
    hour_cycle: file.locale?.hour_cycle ?? effective?.locale?.hour_cycle ?? undefined,
    date_style: file.locale?.date_style ?? effective?.locale?.date_style ?? undefined,
  };
}

function fileTheme(file: AppSettings): ThemePreference | undefined {
  return file.appearance?.theme ?? undefined;
}

/** The installed pack to show: the saved tag's, else the one the browser's languages pick among the usable packs; `null` shows English. */
export function wantedLanguagePack(list: LanguagesListResponse, saved: Locale | null, preferred?: readonly string[]): InstalledLanguagePack | null {
  const usable = list.installed.filter(isUsableLanguagePack);
  const tag = saved ?? pickBrowserLanguage(usable.map((p) => p.manifest.language), preferred);
  return usable.find((p) => p.manifest.language === tag) ?? null;
}

/**
 * Keeps the words on screen in step with the installed packs: on start, on every new list, when
 * the saved tag changes (`apply`) and when the window gets the focus again. It fetches the wanted
 * pack's served words when the copy held is not theirs, and lets go of them when no usable pack
 * is wanted, so English shows and the saved tag is kept. Until the daemon answers, the
 * first-paint copy stays.
 */
function startApplyingLanguage(client: LanguagesApiClient): { readonly apply: () => void; readonly stop: () => void } {
  let request = 0;
  const apply = (): void => {
    const { list } = useLanguagesStore.getState();
    if (list === null) return;
    request += 1;
    const mine = request;
    const pack = wantedLanguagePack(list, getStoredLocale());
    if (pack === null) {
      setLanguagePack(null);
      return;
    }
    const tag = pack.manifest.language;
    void client.catalog(tag).then((catalog) => {
      const held = getLanguagePack();
      if (mine === request && (held?.language !== tag || held.messages_hash !== catalog.messages_hash)) setLanguagePack(catalog);
    }, () => undefined);
  };
  const refresh = (): void => {
    void useLanguagesStore.getState().refresh(client);
  };
  const stopList = useLanguagesStore.subscribe((state, prev) => {
    if (state.list !== prev.list) apply();
  });
  window.addEventListener('focus', refresh);
  window.addEventListener('languagechange', apply);
  refresh();
  return {
    apply,
    stop: (): void => {
      stopList();
      window.removeEventListener('focus', refresh);
      window.removeEventListener('languagechange', apply);
    },
  };
}

/**
 * Applies the first-paint copy at once, then follows the settings store: every load or change
 * of the settings file is applied and rewrites both copies. A theme the user picks anywhere is
 * saved with one PATCH; a theme that came from the file sends none. With `languages`, the
 * installed language packs are followed too. Returns the stop function.
 */
export function startApplyingSettings(client: SettingsClient, languages?: LanguagesApiClient): () => void {
  const language = languages === undefined ? null : startApplyingLanguage(languages);
  let lastSaved: Locale | null | undefined;
  syncThemeFromStorage();
  let copy = readPrefsCopy();
  applyPrefsCopy(copy);
  // The start screen applies once, when the app starts: from the copy now, or from the first
  // load when there is no copy and the user has not navigated meanwhile.
  let startScreenPending = copy.start_page === undefined;
  if (copy.start_page !== undefined) useNavigationStore.getState().setActivePage(copy.start_page);
  const stopNavigation = useNavigationStore.subscribe((state, prev) => {
    if (state.activePage !== prev.activePage || state.activeSessionId !== prev.activeSessionId) {
      startScreenPending = false;
    }
  });

  // A theme the user picks is never replaced by a load that began before the pick was saved:
  // `picks` counts the picks, and a load (the store's `loading` turning on) remembers how many
  // there were when it began and whether one was still being saved.
  let lastTheme = getStoredThemePreference();
  let picks = 0;
  let picksSaving = 0;
  let loadPicks = 0;
  let loadBeganWhileSaving = false;
  // Set when this tab saw the file lose its theme (a Reset): the next values in force that
  // arrive then decide the theme. A file that never had a theme keeps the browser's saved one,
  // such as a theme picked before the settings file existed, and nothing is sent for it.
  let themeLost = false;
  const stopTheme = subscribeTheme(() => {
    const theme = getStoredThemePreference();
    if (theme === lastTheme) return;
    lastTheme = theme;
    picks += 1;
    const store = useAppSettingsStore.getState();
    if (store.settings.appearance?.theme === theme) return;
    picksSaving += 1;
    // A merge patch of the theme alone: resending the rest of the group could restore a value
    // another change saved meanwhile.
    void store.patch(client, { appearance: { theme } }).finally(() => {
      picksSaving -= 1;
    });
  });

  // The file wins on every load and write (D-067): a key it lacks takes the value in force, so a
  // Reset here or on another device shows at once. Only while the values in force are unknown
  // does a key the file lacks keep the copy's value.
  const stopSettings = useAppSettingsStore.subscribe((state, prev) => {
    if (state.loading && !prev.loading) {
      loadPicks = picks;
      loadBeganWhileSaving = picksSaving > 0;
    }
    const settingsChanged = state.settings !== prev.settings;
    if (!settingsChanged && state.effective === prev.effective) return;
    const file = state.settings;
    const themeIsStale = picksSaving > 0 || (state.loading && (loadBeganWhileSaving || loadPicks !== picks));
    const theme = fileTheme(file);
    if (theme !== undefined) themeLost = false;
    else if (settingsChanged && fileTheme(prev.settings) !== undefined) themeLost = true;
    let next: ThemePreference | undefined;
    if (theme !== undefined) {
      if (settingsChanged) next = theme;
    } else if (themeLost && state.effective !== null && state.effective !== prev.effective) {
      // The values in force read after the loss: their theme, or the app default Light.
      next = state.effective.settings.appearance?.theme ?? 'light';
      themeLost = false;
    }
    if (themeIsStale) themeLost = false;
    if (next !== undefined && !themeIsStale) {
      lastTheme = next;
      if (getStoredThemePreference() !== next) setThemePreference(next);
    }
    copy = state.effective !== null ? fileOverEffective(file, state.effective.settings) : mergeFileIntoCopy(copy, file);
    writePrefsCopy(copy);
    applyPrefsCopy(copy);
    // The saved language wins as the theme does; none saved follows the browser (D-068). A tag
    // with no usable pack shows English and stays saved.
    const saved = file.locale?.language ?? state.effective?.settings.locale?.language ?? null;
    setLocale(saved);
    if (saved !== lastSaved) {
      lastSaved = saved;
      language?.apply();
    }
    if (startScreenPending && copy.start_page !== undefined) {
      useNavigationStore.getState().setActivePage(copy.start_page);
    }
    startScreenPending = false;
  });

  return (): void => {
    stopNavigation();
    stopTheme();
    stopSettings();
    language?.stop();
  };
}
