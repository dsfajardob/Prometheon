import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { BrowseDirectoryResponse } from '@prometheon/contracts';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ErrorBoundary, ErrorState, FolderPickerModal, GlossaryNavigationProvider, NodeStatusBadge, QuotaStatusBadge,
  RelativeTime, RunStatusBadge, TermHint, formatDateTime, glossaryTerms, setLanguagePack, setLocale,
} from './index';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  setLanguagePack(null);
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

/** The words the shared parts show in English. */
const COPY: readonly string[] = ['Running', 'Rolled Back', 'Quota Exhausted', '5 minutes ago', 'This did not load.', 'Try again',
  'Something went wrong on this screen.', 'Home', 'Copy details', 'Select Folder', 'Locations', 'Read-only', 'Cancel'];

describe('@prometheon/ui speaks the chosen language (LANGUAGE-02)', () => {
  it('draws status, time, errors and the folder picker in English', async () => {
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
    await screen.findByText('Locations');
    for (const words of COPY) expect(screen.getAllByText(words).length, words).toBeGreaterThan(0);
    fireEvent.focus(screen.getByTestId('rt'));
    expect(screen.getByRole('tooltip').textContent).toBe(formatDateTime(NOW - 5 * 60_000, 'en'));
  });

  it('switches a term hint and its Learn more link with the language, from the pack\'s words', () => {
    render(
      <GlossaryNavigationProvider onOpenTerm={() => undefined}><TermHint term="round" /></GlossaryNavigationProvider>,
    );
    expect(screen.getByTestId('term-hint-round').textContent).toBe('Round');
    act(() => {
      // A made-up pack (`qps` is a private-use code): the core's tests read no real language.
      setLanguagePack({
        language: 'qps', name: 'Pseudo', messages_hash: 'h',
        messages: { 'glossary.round.label': '[Round]', 'glossary.round.explanation': '[One pass.]', 'glossary.learnMore': '[More]' },
      });
      setLocale('qps');
    });
    fireEvent.focus(screen.getByTestId('term-hint-round'));
    expect(screen.getByTestId('term-hint-round').textContent).toBe('[Round]');
    expect(screen.getByRole('tooltip').textContent).toBe(glossaryTerms('qps').round.explanation);
    expect(glossaryTerms('qps').round.explanation).toBe('[One pass.]');
    expect(screen.getByRole('button', { name: '[More]' })).toBeDefined();
  });
});
