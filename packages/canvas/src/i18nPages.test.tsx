import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { planRing, windowNotes } from '@prometheon/contracts';
import type { ActivityDay, PlanWindowState } from '@prometheon/contracts';
import { setLanguagePack, setLocale, translate } from '@prometheon/ui';
import { describeDay } from './home/ActivityCalendarSection';
import { CommitIdentityChip } from './home/CommitIdentityChip';
import AppearanceSection from './settings/AppearanceSection';
import NotificationsSection from './settings/NotificationsSection';
import { BUILTIN_SETTINGS_SECTION_PLUGINS } from './settings/builtinSections';
import { searchSettings } from './settings/settingsSearch';

afterEach(() => { cleanup(); setLanguagePack(null); setLocale(null); });

/** A made-up pack: `qps` is a private-use code, so the core's tests read no real language. */
function choosePseudo(messages: Readonly<Record<string, string>>): void {
  setLanguagePack({ language: 'qps', name: 'Pseudo', messages_hash: 'h', messages });
  setLocale('qps');
}

const DAY: ActivityDay = {
  day_iso: '2026-12-01', in_range: true, sessions: 1, delivered_cards: 3, tokens: 1500, plan_share_used: 0.42,
  levels: { sessions: 1, delivered_cards: 2, tokens: 1, plan_share: 2 },
};

describe('settings, plans and Home pages in the chosen language (LANGUAGE-05)', () => {
  it('the settings search finds a setting by the words on screen', () => {
    expect(searchSettings(BUILTIN_SETTINGS_SECTION_PLUGINS, 'theme').map((hit) => [hit.label, hit.sectionLabel])).toEqual([
      ['Theme', 'Appearance'],
      ['Raw theme CSS (developer)', 'Appearance'],
    ]);
    choosePseudo({ 'settings.entry.theme': 'Zheme' });
    expect(searchSettings(BUILTIN_SETTINGS_SECTION_PLUGINS, 'zheme').map((hit) => [hit.label, hit.sectionLabel])).toEqual([['Zheme', 'Appearance']]);
  });

  it('a square of the activity calendar reads in the chosen language', () => {
    expect(describeDay(DAY, 'sessions', 'en')).toBe('2026-12-01: 1 session');
    expect(describeDay(DAY, 'plan_share', 'en')).toBe('2026-12-01: plan share 42%');
  });

  it('writes the plan window notes in English by default and from the catalog when asked (LANGUAGE-05B)', () => {
    const now = Date.UTC(2026, 11, 26, 12);
    const w: PlanWindowState = {
      harness_id: 'Codex', read_at_utc_ms: now - 26 * 3_600_000, level: 'ok', stale: true, reset_since: false,
      sample: { window_key: 'five_hour', label: '5 hours', used_percent: 40, resets_at_utc_ms: now + 125 * 60_000 },
    };
    expect(windowNotes(w, now)).toEqual(['resets in 2h 05m', 'read 1d 2h ago']);
    choosePseudo({ 'plans.text.resetsIn': '[resets in {span}]' });
    expect(windowNotes(w, now, (code, params) => translate('qps', `plans.text.${code}`, params))).toEqual(['[resets in 2h 05m]', 'read 1d 2h ago']);
    const view = { windows: [w], atLimit: ['Codex'], nowUtcMs: now };
    expect(planRing(view, 'Codex')?.text).toBe('Plan limit reached, 5 hours window 40% used');
  });

  it('draws the settings sections and the commit chip from the catalog (LANGUAGE-05C)', () => {
    render(<><AppearanceSection onDirtyChange={(): void => undefined} focusedEntryId={null} /><NotificationsSection onDirtyChange={(): void => undefined} focusedEntryId={null} /></>);
    expect(Array.from(screen.getByTestId('settings-motion-select').querySelectorAll('option')).map((o) => o.textContent)).toEqual(['Follow the system', 'Reduced']);
    expect(screen.getByTestId('settings-notifications-test').textContent).toBe('Send a test');
    render(<CommitIdentityChip global={{ global: null, stale: false, read: true, folders: [] }} anyFolderDiffers={false} checking={false} onCheckAgain={(): void => undefined} />);
    expect(screen.getByTestId('home-commit-identity-label').textContent).toBe('No Git identity');
  });
});
