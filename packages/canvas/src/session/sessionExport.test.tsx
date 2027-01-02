import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { SessionViewProps } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { SummaryView } from './SummaryView';

const SESSION = makeSession({ id: 'ses_export', title: 'Export me' });
const props: SessionViewProps = { session: SESSION, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['summary'], onAddTurn: () => {} };

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('Summary export (EXPORT-04)', () => {
  it('downloads the daemon-made zip, never a zip assembled in the browser', async () => {
    const exportSession = vi.fn(async () => new Blob(['PK'], { type: 'application/zip' }));
    const created: Blob[] = [];
    vi.spyOn(URL, 'createObjectURL').mockImplementation((b) => { if (b instanceof Blob) created.push(b); return 'blob:x'; });
    vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
    useSessionStore.setState({ sessions: [SESSION], client: { ...createSpec003ApiClient('http://daemon.test'), exportSession } });
    render(<SummaryView {...props} />);
    fireEvent.click(screen.getByTestId('summary-export-menu'));
    fireEvent.click(await screen.findByTestId('summary-export-session'));
    await waitFor(() => { expect(screen.getByTestId('summary-feedback-banner').textContent).toContain('session-ses_export.zip'); });
    expect(exportSession).toHaveBeenCalledWith('ses_export');
    expect(created).toHaveLength(1);
    expect(created[0]?.type).toBe('application/zip');
  });

  it('says why when the export fails and offers no export without a daemon', async () => {
    const exportSession = vi.fn(async (): Promise<Blob> => { throw new Spec002ApiError(404, 'The session could not be exported (HTTP 404)', []); });
    useSessionStore.setState({ sessions: [SESSION], client: { ...createSpec003ApiClient('http://daemon.test'), exportSession } });
    render(<SummaryView {...props} />);
    fireEvent.click(screen.getByTestId('summary-export-menu'));
    fireEvent.click(await screen.findByTestId('summary-export-session'));
    const error = await screen.findByTestId('summary-export-error');
    expect(error.getAttribute('role')).toBe('alert');
    expect(error.className).toContain('text-status-error');
    cleanup();
    useSessionStore.setState({ sessions: [SESSION], client: null });
    render(<SummaryView {...props} />);
    fireEvent.click(screen.getByTestId('summary-export-menu'));
    await screen.findByTestId('summary-write-text');
    expect(screen.queryByTestId('summary-export-session')).toBeNull();
  });
});
