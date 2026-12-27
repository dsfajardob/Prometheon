import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SessionViewTab } from '@prometheon/contracts';
import { useAppSettingsStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { AppPage } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { setLocale } from '@prometheon/ui';
import { FlowWorkbench } from './FlowWorkbench';

const flush = async (): Promise<void> => { await act(async () => { await new Promise((r) => { setTimeout(r, 0); }); }); };

/** What people wrote and what agents produced: it reads as written in any language. */
const TITLE = 'Calculadora sin bordes';
const BRIEF = 'Build a calculator with a plot';
const TURN = 'Write the spec';
const AGENT = 'Ada Lovelace';
const CARD = 'Plot the sine wave';
const OUTPUT = 'The spec is ready for review.';

/** A date and time as the Spanish formatters write them, e.g. "27 dic 2026, 08:01". */
const SPANISH_DATE_TIME = /\d{1,2} (ene|feb|mar|abr|may|jun|jul|ago|sept?|oct|nov|dic) \d{4}, \d{2}:\d{2}/u;

beforeEach(() => {
  vi.stubGlobal('fetch', () => Promise.reject(new TypeError('no daemon in tests')));
  localStorage.clear();
  setLocale('es');
  useNavigationStore.getState().resetNavigation();
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  const now = Date.now();
  const tokens = { input_tokens: 1_234_567, output_tokens: 1_000 };
  useSessionStore.getState().setSessions([makeSession({
    id: 'ses_es', title: TITLE, brief: BRIEF, status: 'NeedsYou', created_at_utc_ms: now - 3_600_000, updated_at_utc_ms: now,
    turns: [makeTurn({
      id: 'trn_es', session_id: 'ses_es', title: TURN, started_at_utc_ms: now - 3_000_000, ended_at_utc_ms: now - 2_000_000, duration_ms: 1_000_000, tokens,
      agents: [makeExec({ agent_name: AGENT, tokens, duration_ms: 1_000_000 })],
      outputs: [{ id: 'out_es', label: 'spec', kind: 'Text', summary: OUTPUT, created_at_utc_ms: now - 2_000_000 }],
    })],
    cards: [makeCard({ session_id: 'ses_es', code: 'C-1', title: CARD })],
  })]);
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); setLocale(null); });

/** Each screen's heading in Spanish, and English chrome it once showed that must be gone; `null` while another task translates it. */
const PAGES: readonly (readonly [AppPage, string | null, readonly string[]])[] = [
  // TODO(LANGUAGE-SWEEP2): "Billed" and "not priced" on Home.
  ['home', 'Inicio', ['Home', 'New session', 'Needs you', 'Continue', 'Projects', 'Open the dashboard']],
  ['search', 'Buscar', ['Search', 'All projects', 'Everything', 'Any time', 'Results', 'Type a word to search.']],
  ['flows', 'Flujos', ['Flows', 'Created flows', 'Templates', 'Import JSON', 'Show archived']],
  ['settings', 'Ajustes', ['Settings', 'Keyboard', 'About']],
  ['glossary', 'Glosario', ['Glossary']],
  ['plans', 'Planes', ['Plans', 'Prices are read from the daemon.']],
  // TODO(LANGUAGE-SWEEP2): the Dashboard's money and token words are still in English.
  ['dashboard', null, []],
  ['watch', 'Seguimiento', ['Watch', 'Second screen', 'No agent is at work right now.', '0 agents at work']],
  // The agent category names ("Dev", "Artist", …) come with AgentCard (LANGUAGE-SWEEP2).
  ['agents', 'Agentes', ['Agents', 'Global agent library', 'List', 'Cards', 'New agent by chat', '+ New agent', 'Open the Library']],
  ['library', 'Biblioteca', ['Library', 'Your library is empty', 'Install', 'Local MCP servers', 'Add MCP']],
  ['builder', 'Empieza una conversación con Builder', ['New chat', 'Include archived', 'No builder chats yet.', 'Send', 'Draft preview', 'Open in editor']],
  ['compare', 'Comparar sesiones', ['Compare sessions', 'Session', 'Pick a session', 'With']],
];

/** Per session view: Spanish chrome, English chrome that must be gone, and what stays as written. */
const VIEWS: readonly (readonly [SessionViewTab, readonly string[], readonly string[], readonly string[]])[] = [
  ['summary', ['Lo que se pidió', 'Panel de rondas', 'Fijar métrica'], ['What was asked', 'Copy as Markdown', 'Round dashboard', 'Pin metric'], [BRIEF]],
  ['turn', ['Agentes', 'Conversación', 'Actividad'], ['Agents', 'Conversation', 'Activity', 'Edit turn', 'Send'], [TURN, AGENT, OUTPUT]],
  ['board', ['Añadir tarjeta', 'En curso', 'Hecho'], ['Add card', 'In progress', 'Done', 'Human review'], [CARD, 'Backlog']],
  ['plan', ['Agrupar por carpeta'], ['Group by folder', 'Implement selected'], []],
  ['graph', ['Enfocar', 'Todos los turnos', 'Pausas'], ['Focus', 'All turns', 'Follow', 'Tidy'], [AGENT]],
  ['usage', ['Totales', 'Tiempo real', 'Tarjetas hechas'], ['Totals', 'Wall time', 'Cards done', 'Open in the dashboard'], [AGENT]],
  ['assets', ['Por flujo', 'Todos los tipos'], ['By flow', 'Every kind'], []],
  ['timeline', ['Como tabla', 'Respuesta a una pregunta'], ['As a table', 'Answer to a question', 'Agent'], [AGENT]],
  ['replay', ['Reproducir', 'Revisar ejecuciones', 'Tarjetas completadas'], ['Play', 'Review runs', 'Completed cards'], [TURN]],
];

const shown = (text: string): number => screen.queryAllByText(text).length;

describe('every screen in Spanish (LANGUAGE-08)', () => {
  it('draws the top-level screens in Spanish and keeps the session as written', async () => {
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    for (const [page, heading, english] of PAGES) {
      act(() => { useNavigationStore.getState().setActivePage(page); });
      await flush();
      expect(document.documentElement.lang).toBe('es');
      if (heading !== null) expect(screen.getAllByRole('heading', { level: 1 }).map((h) => h.textContent)).toContain(heading);
      expect(english.filter((text) => shown(text) > 0), page).toEqual([]);
    }
    act(() => { useNavigationStore.getState().setActivePage('home'); });
    await flush();
    expect(shown(TITLE)).toBeGreaterThan(0);
    expect(screen.getByTestId('page-home').textContent).toMatch(/1,2\s?M/u);
  });

  it('draws the 9 session views in Spanish with Spanish dates and numbers and the work as written', async () => {
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    act(() => { useNavigationStore.getState().openSession('ses_es'); });
    for (const [tab, spanish, english, asWritten] of VIEWS) {
      fireEvent.click(screen.getByTestId(`session-tab-${tab}`));
      const view = await screen.findByTestId(`session-view-${tab}`);
      expect(document.documentElement.lang).toBe('es');
      expect([...spanish, ...asWritten].filter((text) => shown(text) === 0), tab).toEqual([]);
      expect(english.filter((text) => shown(text) > 0), tab).toEqual([]);
      if (tab === 'turn') expect(view.textContent).toMatch(SPANISH_DATE_TIME);
      if (tab === 'usage') expect(view.textContent).toContain('1.234.567');
    }
  });
});
