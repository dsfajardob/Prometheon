import { createContext, useContext, useMemo } from 'react';
import type { ReactElement } from 'react';
import type { CompiledThemePack, ThemePartName } from '@prometheon/contracts';
import { ThemePreviewProvider, cn, useI18n } from '@prometheon/ui';
import type { ResolvedTheme, ThemeAssetResolver, ThemeEffectsLevel } from '@prometheon/ui';

/** A group of contract parts rendered inside `ThemeSpecimen`. */
export interface SpecimenEntry {
  /** Stable id for ordering and `data-testid="specimen-group-<id>"`. */
  readonly id: string;
  /** Group heading shown inside the specimen pane. */
  readonly title: string;
  /** Sort order (lower renders first). */
  readonly order: number;
  /** Contract parts demonstrated by this entry. */
  readonly parts: readonly ThemePartName[];
  /** Renders the group's samples inside the active `ThemePreviewProvider`. */
  readonly render: () => ReactElement;
}

interface SpecimenModule {
  readonly specimenEntry?: SpecimenEntry | undefined;
}

const SPECIMEN_MODULES = import.meta.glob<SpecimenModule>('./specimen/*.tsx', { eager: true });

const SpecimenModeContext = createContext<ResolvedTheme>('light');

/** Returns the color mode (`light` or `dark`) of the enclosing specimen pane. */
export function useSpecimenMode(): ResolvedTheme {
  return useContext(SpecimenModeContext);
}

/** All registered specimen entries from `./specimen/*.tsx`, sorted by `order` then `id`. */
export function getSpecimenEntries(): readonly SpecimenEntry[] {
  const entries: SpecimenEntry[] = [];
  for (const mod of Object.values(SPECIMEN_MODULES)) {
    if (mod.specimenEntry !== undefined) entries.push(mod.specimenEntry);
  }
  return entries.sort((a, b) => a.order - b.order || a.id.localeCompare(b.id));
}

export interface ThemeSpecimenProps {
  /** Compiled pack to preview, or `null` for the built-in `base` theme. */
  readonly pack: CompiledThemePack | null;
  /** Mode(s) to render; defaults to `'both'` (or the pack's single mode when one-mode). */
  readonly mode?: 'light' | 'dark' | 'both' | undefined;
  readonly resolveAsset?: ThemeAssetResolver | undefined;
  readonly effectsLevel?: ThemeEffectsLevel | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

function resolveModes(pack: CompiledThemePack | null, mode: 'light' | 'dark' | 'both'): readonly ResolvedTheme[] {
  if (pack !== null && pack.modes.length === 1) {
    return [pack.modes[0] ?? 'light'];
  }
  return mode === 'both' ? ['light', 'dark'] : [mode];
}

/**
 * Preview panel rendering every registered specimen group (`./specimen/*.tsx`) inside scoped
 * `ThemePreviewProvider` subtrees in light and dark mode, with zero hardcoded colors.
 */
export function ThemeSpecimen(props: ThemeSpecimenProps): ReactElement {
  const { pack, mode = 'both', resolveAsset, effectsLevel, className, testId = 'theme-specimen' } = props;
  const { t } = useI18n();
  const entries = useMemo(() => getSpecimenEntries(), []);
  const modes = useMemo(() => resolveModes(pack, mode), [pack, mode]);

  return (
    <section data-testid={testId} className={cn('flex flex-col gap-3', className)}>
      <header className="flex flex-col gap-0.5">
        <h3 className="text-sm font-semibold tracking-tight text-foreground">{t('themes.specimen.title')}</h3>
        <p className="text-xs text-muted-foreground">{t('themes.specimen.hint')}</p>
      </header>
      <div className={cn('grid gap-4', modes.length > 1 ? 'grid-cols-1 xl:grid-cols-2' : 'grid-cols-1')}>
        {modes.map((paneMode) => (
          <ThemePreviewProvider
            key={paneMode}
            pack={pack}
            mode={paneMode}
            {...(resolveAsset !== undefined ? { resolveAsset } : {})}
            {...(effectsLevel !== undefined ? { effectsLevel } : {})}
            testId={`${testId}-${paneMode}`}
            className="flex flex-col gap-4 rounded-xl border border-border bg-background p-4 text-foreground"
          >
            <SpecimenModeContext.Provider value={paneMode}>
              <div className="flex items-center justify-between border-b border-border pb-2">
                <span className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                  {t(paneMode === 'light' ? 'themes.mode.light' : 'themes.mode.dark')}
                </span>
                <span className="font-mono text-2xs tabular-nums text-muted-foreground">{pack?.id ?? t('themes.builtin.name')}</span>
              </div>
              {entries.map((entry) => (
                <div key={entry.id} data-testid={`specimen-group-${entry.id}`} className="flex flex-col gap-2">
                  <h4 className="text-2xs font-medium uppercase tracking-wide text-muted-foreground">{entry.title}</h4>
                  {entry.render()}
                </div>
              ))}
            </SpecimenModeContext.Provider>
          </ThemePreviewProvider>
        ))}
      </div>
    </section>
  );
}
