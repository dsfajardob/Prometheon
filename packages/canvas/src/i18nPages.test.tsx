import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { planRing, windowNotes } from '@prometheon/contracts';
import type { ActivityDay, ActivityMetric, PlanWindowState } from '@prometheon/contracts';
import { setLocale, translate } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { describeDay } from './home/ActivityCalendarSection';
import { CommitIdentityChip } from './home/CommitIdentityChip';
import AppearanceSection from './settings/AppearanceSection';
import NotificationsSection from './settings/NotificationsSection';
import { BUILTIN_SETTINGS_SECTION_PLUGINS } from './settings/builtinSections';
import { searchSettings } from './settings/settingsSearch';

afterEach(() => { cleanup(); setLocale('en'); });

const DAY: ActivityDay = {
  day_iso: '2026-12-01', in_range: true, sessions: 1, delivered_cards: 3, tokens: 1500, plan_share_used: 0.42,
  levels: { sessions: 1, delivered_cards: 2, tokens: 1, plan_share: 2 },
};

describe('settings, plans and Home pages in Spanish (LANGUAGE-05)', () => {
  it.each([
    ['en', 'theme', [['Theme', 'Appearance'], ['Raw theme CSS (developer)', 'Appearance']]],
    ['es', 'tema', [['Tema', 'Apariencia'], ['CSS en bruto de los temas (desarrollo)', 'Apariencia']]],
    ['es', 'copia diaria', [['Copia de seguridad diaria automática', 'Datos y almacenamiento']]],
    ['es', 'idioma', [['Idioma', 'Personal']]],
  ] as const)('the settings search in %s finds "%s"', (locale: Locale, query: string, expected) => {
    setLocale(locale);
    expect(searchSettings(BUILTIN_SETTINGS_SECTION_PLUGINS, query).map((hit) => [hit.label, hit.sectionLabel])).toEqual(expected);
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

  it('writes the plan window notes in English by default and in Spanish from the catalog (LANGUAGE-05B)', () => {
    const now = Date.UTC(2026, 11, 26, 12);
    const w: PlanWindowState = {
      harness_id: 'Codex', read_at_utc_ms: now - 26 * 3_600_000, level: 'ok', stale: true, reset_since: false,
      sample: { window_key: 'five_hour', label: '5 hours', used_percent: 40, resets_at_utc_ms: now + 125 * 60_000 },
    };
    expect(windowNotes(w, now)).toEqual(['resets in 2h 05m', 'read 1d 2h ago']);
    expect(windowNotes(w, now, (code, params) => translate('es', `plans.text.${code}`, params))).toEqual(['se renueva en 2 h 05 min', 'leído hace 1 d 2 h']);
    const view = { windows: [w], atLimit: ['Codex'], nowUtcMs: now };
    expect(planRing(view, 'Codex')?.text).toBe('Plan limit reached, 5 hours window 40% used');
    expect(planRing(view, 'Codex', (code, params) => translate('es', `plans.text.${code}`, params))?.text).toBe('Límite del plan alcanzado, ventana 5 hours con 40 % usado');
  });

  it('draws the settings sections and the commit chip in Spanish (LANGUAGE-05C)', () => {
    setLocale('es');
    render(<><AppearanceSection onDirtyChange={(): void => undefined} focusedEntryId={null} /><NotificationsSection onDirtyChange={(): void => undefined} focusedEntryId={null} /></>);
    expect(Array.from(screen.getByTestId('settings-motion-select').querySelectorAll('option')).map((o) => o.textContent)).toEqual(['Seguir el sistema', 'Reducido']);
    expect(screen.getByTestId('settings-notifications-test').textContent).toBe('Enviar una prueba');
    render(<CommitIdentityChip global={{ global: null, stale: false, read: true, folders: [] }} anyFolderDiffers={false} checking={false} onCheckAgain={(): void => undefined} />);
    expect(screen.getByTestId('home-commit-identity-label').textContent).toBe('Sin identidad de Git');
  });
});
