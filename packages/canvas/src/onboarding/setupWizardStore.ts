import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { EffectivePreferences, HarnessOverview, InstalledThemePack, ThemePackId } from '@prometheon/contracts';
import { getLocalStorage } from '@prometheon/domain';
import type { AppSettingsWithSetup } from '@prometheon/domain';

/** Local fallback flag preventing the first-run wizard from re-opening unexpectedly. */
export const SETUP_COMPLETED_STORAGE_KEY: string = 'prometheon.setup.completed.v1';

/** Preferred presentation order for bundled themes in the setup wizard. */
const FEATURED_THEME_ORDER: readonly ThemePackId[] = ['kiln', 'bored', 'ink', 'faceplate', 'bitfire'];

export type WizardHarnessStatus = 'ready' | 'needs_signin' | 'not_installed';

/** Reads the local fallback completion flag safely (returns false when storage is unavailable). */
export function isLocalSetupCompleted(): boolean {
  try {
    return getLocalStorage()?.getItem(SETUP_COMPLETED_STORAGE_KEY) === '1';
  } catch {
    return false;
  }
}

/** Marks setup completed in localStorage as a resilient fallback alongside daemon settings. */
export function markLocalSetupCompleted(): void {
  try {
    getLocalStorage()?.setItem(SETUP_COMPLETED_STORAGE_KEY, '1');
  } catch {
    // Storage may be unavailable or full; daemon settings remain the primary record.
  }
}

/** Clears the local completion flag (used in tests). */
export function clearLocalSetupCompleted(): void {
  try {
    getLocalStorage()?.removeItem(SETUP_COMPLETED_STORAGE_KEY);
  } catch {
    // Ignore unavailable storage.
  }
}

/** Checks whether setup is marked completed in either user settings or daemon effective settings. */
export function isSettingsSetupCompleted(
  settings: AppSettingsWithSetup,
  effective: EffectivePreferences | null,
): boolean {
  if (settings.setup_completed === true) return true;
  if (effective !== null && 'setup_completed' in effective.settings) {
    return effective.settings.setup_completed === true;
  }
  return false;
}

export interface AutoOpenSetupWizardInput {
  readonly enabled: boolean;
  readonly settings: AppSettingsWithSetup;
  readonly effective: EffectivePreferences | null;
}

/**
 * Determines whether the first-run setup wizard should auto-open.
 * Returns `true` ONLY when all four guards hold:
 * 1. `enabled` is true (`enableFirstRunWizard` prop, false by default for tests).
 * 2. Settings have loaded from the daemon (`effective !== null`).
 * 3. Neither `setup_completed` nor `localStorage['prometheon.setup.completed.v1']` marks completion.
 * 4. The user has no pre-existing configured setup (`default_cli`, `appearance.theme_pack`, `profile.display_name`).
 */
export function shouldAutoOpenSetupWizard(input: AutoOpenSetupWizardInput): boolean {
  const { enabled, settings, effective } = input;
  if (!enabled) return false;
  if (effective === null) return false;
  if (isSettingsSetupCompleted(settings, effective)) return false;
  if (isLocalSetupCompleted()) return false;
  const hasExistingSetup =
    settings.default_cli != null ||
    settings.appearance?.theme_pack != null ||
    settings.profile?.display_name != null;
  return !hasExistingSetup;
}

/** Classifies a detected CLI harness into a calm plain-language onboarding status. */
export function classifyWizardHarnessStatus(harness: HarnessOverview): WizardHarnessStatus {
  if (!harness.detection.installed) return 'not_installed';
  if (harness.detection.login === 'signed_out') return 'needs_signin';
  return 'ready';
}

/** Sorts harnesses for Step 2: ready first, then sign-in needed, then not installed. */
export function sortWizardHarnesses(harnesses: readonly HarnessOverview[]): readonly HarnessOverview[] {
  const rank: Readonly<Record<WizardHarnessStatus, number>> = {
    ready: 0,
    needs_signin: 1,
    not_installed: 2,
  };
  return harnesses
    .map((harness, index) => ({ harness, index, order: rank[classifyWizardHarnessStatus(harness)] }))
    .sort((a, b) => a.order - b.order || a.index - b.index)
    .map((entry) => entry.harness);
}

/** Finds the first ready (or fallback first installed) harness to auto-suggest in Step 3. */
export function suggestDefaultHarnessId(harnesses: readonly HarnessOverview[]): string {
  const firstReady = harnesses.find((h) => classifyWizardHarnessStatus(h) === 'ready');
  if (firstReady !== undefined) return firstReady.descriptor.harness_id;
  const firstInstalled = harnesses.find((h) => h.detection.installed);
  return firstInstalled?.descriptor.harness_id ?? '';
}

/**
 * Sorts usable installed theme packs with `kiln` first, followed by `bored`, `ink`, `faceplate`,
 * `bitfire`, and any remaining usable installed packs alphabetically by display name.
 * `base` is rendered separately after the installed packs.
 */
export function sortWizardThemePacks(installed: readonly InstalledThemePack[]): readonly InstalledThemePack[] {
  const usable = installed.filter(
    (entry) => entry.unusable == null && entry.compiled_hash != null && entry.manifest.id !== BUILTIN_THEME_ID,
  );
  const rankOf = (id: ThemePackId): number => {
    const idx = FEATURED_THEME_ORDER.indexOf(id);
    return idx >= 0 ? idx : FEATURED_THEME_ORDER.length;
  };
  return [...usable].sort((a, b) => {
    const rankDiff = rankOf(a.manifest.id) - rankOf(b.manifest.id);
    if (rankDiff !== 0) return rankDiff;
    return a.manifest.name.localeCompare(b.manifest.name);
  });
}

export interface SetupWizardState {
  readonly isOpen: boolean;
  /** Ensures first-run auto-open triggers at most once per app session. */
  readonly autoOpenHandled: boolean;
  readonly open: () => void;
  readonly close: () => void;
  readonly openForFirstRun: () => void;
  readonly markAutoOpenEvaluated: () => void;
  readonly reset: () => void;
}

export const useSetupWizardStore: UseBoundStore<StoreApi<SetupWizardState>> = create<SetupWizardState>((set) => ({
  isOpen: false,
  autoOpenHandled: false,
  open: (): void => {
    set({ isOpen: true });
  },
  close: (): void => {
    set({ isOpen: false });
  },
  openForFirstRun: (): void => {
    set({ isOpen: true, autoOpenHandled: true });
  },
  markAutoOpenEvaluated: (): void => {
    set({ autoOpenHandled: true });
  },
  reset: (): void => {
    set({ isOpen: false, autoOpenHandled: false });
  },
}));
