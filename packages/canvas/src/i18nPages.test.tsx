import { afterEach, describe, expect, it } from 'vitest';
import type { ActivityDay, ActivityMetric } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { describeDay } from './home/ActivityCalendarSection';
import { BUILTIN_SETTINGS_SECTION_PLUGINS } from './settings/builtinSections';
import { searchSettings } from './settings/settingsSearch';

afterEach(() => { setLocale('en'); });

const DAY: ActivityDay = {
  day_iso: '2026-12-01', in_range: true, sessions: 1, delivered_cards: 3, tokens: 1500, plan_share_used: 0.42,
  levels: { sessions: 1, delivered_cards: 2, tokens: 1, plan_share: 2 },
};

describe('settings, plans and Home pages in Spanish (LANGUAGE-05)', () => {
  it.each([
    ['en', 'theme', 'Theme', 'Appearance'],
    ['es', 'tema', 'Tema', 'Apariencia'],
    ['es', 'copia diaria', 'Copia de seguridad diaria automática', 'Datos y almacenamiento'],
    ['es', 'idioma', 'Idioma', 'Personal'],
  ] as const)('the settings search in %s finds "%s"', (locale: Locale, query: string, label: string, section: string) => {
    setLocale(locale);
    expect(searchSettings(BUILTIN_SETTINGS_SECTION_PLUGINS, query).map((hit) => [hit.label, hit.sectionLabel])).toEqual([[label, section]]);
  });

  it('names every Settings section in Spanish', () => {
    setLocale('es');
    expect(BUILTIN_SETTINGS_SECTION_PLUGINS.map((section) => section.label)).toEqual([
      'Personal', 'Valores predeterminados', 'Apariencia', 'Notificaciones', 'Proyectos', 'Ejecución y límites',
      'Planes y precios', 'Plugins', 'Datos y almacenamiento', 'Teclado', 'Acerca de', 'Orquestador',
    ]);
  });

  it.each([
    ['sessions', 'en', '2026-12-01: 1 session'],
    ['sessions', 'es', '2026-12-01: 1 sesión'],
    ['delivered_cards', 'es', '2026-12-01: 3 tarjetas entregadas'],
    ['plan_share', 'es', '2026-12-01: parte del plan 42%'],
  ] as const)('a %s square reads in %s', (metric: ActivityMetric, locale: Locale, text: string) => {
    expect(describeDay(DAY, metric, locale)).toBe(text);
  });
});
