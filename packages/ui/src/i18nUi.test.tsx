import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { BrowseDirectoryResponse } from '@prometheon/contracts';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ErrorBoundary, ErrorState, FolderPickerModal, GlossaryNavigationProvider, NodeStatusBadge, QuotaStatusBadge,
  RelativeTime, RunStatusBadge, TermHint, formatDateTime, glossaryTerms, setLocale,
} from './index';
import type { GlossaryTermId, Locale } from './index';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  setLocale('en');
  localStorage.clear();
});

const NOW = Date.UTC(2026, 11, 26, 12, 0, 0);
const BROWSE: BrowseDirectoryResponse = {
  current_path: '/Users/dev', parent_path: '/Users', is_writable_on_disk: true, git_branch: null, shortcuts: [],
  entries: [{ name: 'Archive', path: '/Users/dev/Archive', is_writable_on_disk: false, git_branch: null, is_hidden: false }],
};

function Crash(): ReactElement {
  throw new Error('boom');
}

/** The words each language shows; the same screens are drawn for both. */
const COPY: Readonly<Record<Locale, readonly string[]>> = {
  en: ['Running', 'Rolled Back', 'Quota Exhausted', '5 minutes ago', 'This did not load.', 'Try again',
    'Something went wrong on this screen.', 'Home', 'Copy details', 'Select Folder', 'Locations', 'Read-only', 'Cancel'],
  es: ['En curso', 'Revertido', 'Cuota agotada', 'hace 5 minutos', 'No se pudo cargar.', 'Reintentar',
    'Algo salió mal en esta pantalla.', 'Inicio', 'Copiar detalles', 'Seleccionar carpeta', 'Ubicaciones', 'Solo lectura', 'Cancelar'],
};

describe('@prometheon/ui speaks the chosen language (LANGUAGE-02)', () => {
  it.each(['en', 'es'] as const)('draws status, time, errors and the folder picker in %s', async (locale) => {
    setLocale(locale);
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    render(
      <>
        <RunStatusBadge status="Running" /><NodeStatusBadge status="RolledBack" /><QuotaStatusBadge kind="Exhausted" />
        <RelativeTime utcMs={NOW - 5 * 60_000} nowUtcMs={NOW} testId="rt" />
        <ErrorState onRetry={() => undefined} />
        <ErrorBoundary onHome={() => undefined}><Crash /></ErrorBoundary>
        <FolderPickerModal isOpen onBrowse={() => Promise.resolve(BROWSE)} onSelect={() => undefined} onClose={() => undefined} />
      </>,
    );
    await screen.findByText(COPY[locale][11] ?? '');
    for (const words of COPY[locale]) expect(screen.getAllByText(words).length, words).toBeGreaterThan(0);
    fireEvent.focus(screen.getByTestId('rt'));
    expect(screen.getByRole('tooltip').textContent).toBe(formatDateTime(NOW - 5 * 60_000, locale));
  });

  it('switches a term hint and its Learn more link with the language, and keeps every Spanish entry short', () => {
    render(
      <GlossaryNavigationProvider onOpenTerm={() => undefined}><TermHint term="round" /></GlossaryNavigationProvider>,
    );
    const label = screen.getByTestId('term-hint-round');
    expect(label.textContent).toBe('Round');
    setLocale('es');
    fireEvent.focus(screen.getByTestId('term-hint-round'));
    expect(screen.getByTestId('term-hint-round').textContent).toBe('Ronda');
    expect(screen.getByRole('tooltip').textContent).toBe(glossaryTerms('es').round.explanation);
    expect(screen.getByRole('button', { name: 'Más información' })).toBeDefined();
    const [en, es] = [glossaryTerms('en'), glossaryTerms('es')];
    for (const id of Object.keys(en).filter((k): k is GlossaryTermId => k in es)) {
      expect(es[id].explanation, id).not.toBe(en[id].explanation);
      expect(es[id].explanation.split(/[.!?](?:\s|$)/u).filter((s) => s.trim() !== '').length, id).toBeLessThanOrEqual(2);
    }
  });
});
