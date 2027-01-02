import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { FAILURE_KINDS, failureCatalogEntry } from '@prometheon/contracts';
import type { FailureInfo } from '@prometheon/contracts';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { en } from './i18n/en';
import { ErrorBanner, FailureNotice, FailureReasonLine, Toaster, toast } from './index';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring|fill)-(zinc|slate|gray|neutral|black|white)\b|\bdark:|transition-all/i;

const CRASH: FailureInfo = {
  kind: 'cli_exit',
  summary: 'Error: the build tool crashed',
  exit_code: 3,
  log_tail: ['building…', 'Error: the build tool crashed'],
  retryable: true,
  run_id: 'run_1',
  node_id: 'n_build',
  at_utc_ms: 1_700_000_000_000,
};

afterEach(() => {
  cleanup();
  toast.clear();
  vi.unstubAllGlobals();
});

describe('FailureNotice (1440x900)', () => {
  it('has plain words for every failure kind, with no engine words on screen', () => {
    const catalog: Readonly<Record<string, string>> = en;
    for (const kind of FAILURE_KINDS) {
      for (const key of Object.values(failureCatalogEntry(kind))) {
        const words = catalog[key];
        expect(words, key).toBeTypeOf('string');
        expect(words, key).not.toMatch(/\b(exit code|stderr|stdout|node|checkpoint|harness|worktree|SCC|fan-out)\b/i);
      }
    }
  });

  it('says what failed, why, what to do and what it said, with the raw details and a copy behind Details', () => {
    const writeText = vi.fn(async (): Promise<void> => undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const { container } = render(
      <FailureNotice failure={CRASH} heading="Step 'Build' failed" testId="notice" actions={<button type="button">Retry step</button>} />,
    );
    const notice = screen.getByTestId('notice');
    expect(notice.getAttribute('role')).toBe('alert');
    expect(notice.getAttribute('data-part')).toBe('alert');
    expect(notice.getAttribute('data-failure-kind')).toBe('cli_exit');
    expect(screen.getByTestId('notice-title').textContent).toBe("Step 'Build' failed: The agent's CLI stopped with an error");
    expect(screen.getByTestId('notice-why').textContent).toContain('The CLI ran but ended before its work was done.');
    expect(screen.getByTestId('notice-next').textContent).toBe('What to do: Open the log to see what it said last, then retry the step.');
    expect(screen.getByTestId('notice-said').textContent).toBe('It said: Error: the build tool crashed');
    expect(screen.getByRole('button', { name: 'Retry step' })).toBeTruthy();

    expect(screen.queryByTestId('notice-details')).toBeNull();
    fireEvent.click(screen.getByTestId('notice-details-toggle'));
    expect(screen.getByTestId('notice-details').textContent).toContain('Exit status 3');
    expect(screen.getByTestId('notice-log-tail').textContent).toBe('building…\nError: the build tool crashed');
    fireEvent.click(screen.getByTestId('notice-copy'));
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining('exit status: 3'));
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('names the branch, the program or the reset time in what to do when the failure knows it', () => {
    render(<FailureNotice failure={{ ...CRASH, kind: 'integration_refused', summary: "The step's run did not succeed.", hint: 'prometheon/session-adb7a3bd' }} testId="branch" />);
    expect(screen.getByTestId('branch-next').textContent).toBe('What to do: Retry the step to redo it on top of prometheon/session-adb7a3bd.');
    // The app's stock words are not "what it said".
    expect(screen.queryByTestId('branch-said')).toBeNull();
  });

  it('gives a row one quiet line with the whole reason on hover', () => {
    render(<FailureReasonLine failure={{ ...CRASH, kind: 'cli_auth', summary: 'Invalid API key · Please run /login' }} testId="line" />);
    const line = screen.getByTestId('line');
    expect(line.textContent).toBe('CLI not signed in · Invalid API key · Please run /login');
    expect(line.getAttribute('title')).toContain('Open a terminal, run the CLI and sign in again');
  });
});

describe('ErrorBanner off-screen', () => {
  it('raises an error toast with a Show button when it appears out of view, and drops it when it goes', () => {
    let report: ((entries: readonly { readonly isIntersecting: boolean }[]) => void) | null = null;
    class Observer {
      constructor(callback: (entries: readonly { readonly isIntersecting: boolean }[]) => void) {
        report = callback;
      }
      observe(): void {}
      disconnect(): void {}
    }
    vi.stubGlobal('IntersectionObserver', Observer);
    const scrollIntoView = vi.fn();
    Element.prototype.scrollIntoView = scrollIntoView;
    const { rerender } = render(
      <>
        <ErrorBanner title="Could not save" messages={['The folder is read-only']} testId="save-error-banner" />
        <Toaster />
      </>,
    );
    expect(screen.queryByText('Show')).toBeNull();
    const banner = screen.getByTestId('save-error-banner');
    // Drawn, below the fold (jsdom draws nothing by itself).
    Object.defineProperty(banner, 'getClientRects', { configurable: true, value: () => [new DOMRect(0, 1200, 400, 40)] });
    act(() => { report?.([{ isIntersecting: false }]); });
    // Once in the banner, once in the toast.
    expect(screen.getAllByText('Could not save')).toHaveLength(2);
    expect(screen.getAllByText('The folder is read-only')).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: 'Show' }));
    expect(scrollIntoView).toHaveBeenCalled();

    rerender(
      <>
        <ErrorBanner title="Could not save" messages={[]} testId="save-error-banner" />
        <Toaster />
      </>,
    );
    expect(screen.queryByText('The folder is read-only')).toBeNull();
  });
});
