import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ArtifactRecord, Session, SessionReportAssetManifest, SessionSummaryResponse, SessionViewProps, SessionViewTab } from '@prometheon/contracts';
import { createSpec003ApiClient, createStarterAgents, useSessionStore } from '@prometheon/domain';
import type { ArtifactsApiClient } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { CardDetailDrawer } from './CardDetailDrawer';
import { SessionWorkspace } from './index';
import { ShareableReportModal } from './ShareableReportModal';
import { SummaryView } from './SummaryView';

const CARD = makeCard({ id: 'crd_1', code: 'C1', title: 'Form checks', column: 'InProgress' });
const SESSION: Session = makeSession({ id: 'ses_sum', title: 'Checks', cards: [CARD] });
const SUMMARY: SessionSummaryResponse = {
  markdown: '# Checks\n\nSanitized by the daemon.\n',
  report: {
    session_id: 'ses_sum', title: 'Checks', brief: 'b', status: 'Completed', completed_cards: [],
    outputs: [{ turn_title: 'Build', label: 'spec', kind: 'Text', summary: 'Two forms checked' }],
    changes: { files: [{ path: 'src/a.rs', status: 'modified', insertions: 2, deletions: 1 }], insertions: 2, deletions: 1 },
    disagreements: [{ card_code: 'C1', approved_by: ['Dev'], objections: [{ agent_label: 'QA', finding: 'no test' }] }],
    send_backs: [{ card_code: 'C1', round: 2, note: 'add a test' }],
    fallbacks: [{ agent_name: 'Dev', meant_harness_id: 'claude', meant_model: 'm1', harness_id: 'codex', model: 'm2', reason: 'rate_limit' }],
    agents: [{ agent_name: 'Dev', runs: 3, tokens: 1200, duration_ms: 4000 }],
    unfinished: [{ card_id: 'crd_1', code: 'C1', title: 'Form checks', column: 'InProgress' }],
    deliveries: [{ target_branch: 'main', delivered_head: 'abc123def456', delivered_at_utc_ms: 1, taken_back: false }],
    images: [{ artifact_id: 'art_img', name: 'screen.png', card_id: 'crd_1', mime: 'image/png' }],
  },
};
const IMAGE: ArtifactRecord = {
  id: 'art_img', session_id: 'ses_sum', turn_id: 'trn_1', card_id: 'crd_1', producer: 'dev', iteration: 1, name: 'screen.png',
  relative_path: 'a/screen.png', type: 'image', mime: 'image/png', blake3_hash: '', size_bytes: 3, created_at_utc_ms: 1,
};
const ARTIFACTS: ArtifactsApiClient = { listArtifacts: vi.fn(() => Promise.resolve([IMAGE])), contentUrl: (id) => `http://daemon.test/api/artifacts/${id}/content`, loadText: () => Promise.resolve('') };
const props = (session: Session): SessionViewProps => ({ session, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['summary'], onAddTurn: () => {} });

function installClients(): void {
  vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response('{}', { status: 404 }))));
  const client = { ...createSpec003ApiClient('http://daemon.test'), getSessionSummary: vi.fn(() => Promise.resolve(SUMMARY)) };
  useSessionStore.setState({ sessions: [SESSION], client, artifactsClient: ARTIFACTS });
}

function Live(live: { readonly onChangeTab: (tab: SessionViewTab) => void }): ReactElement {
  const session = useSessionStore((s) => s.sessions[0]) ?? SESSION;
  return <SessionWorkspace session={session} activeTab="usage" agents={createStarterAgents(1)} onChangeTab={live.onChangeTab} onBackToHome={() => {}} />;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.setState({ sessions: [], client: null, artifactsClient: null });
});

describe('SummaryView (SUMMARY-03, 1440x900)', () => {
  it('shows a picture once: one the Media assets list holds is not under What it looks like again', async () => {
    installClients();
    const images = [
      { artifact_id: 'art_img', name: 'screen.png', card_id: 'crd_1', mime: 'image/png', relative_path: 'a/screen.png' },
      { artifact_id: 'art_other', name: 'other.png', mime: 'image/png', relative_path: 'shots/other.png' },
    ];
    const getSessionSummary = vi.fn(() => Promise.resolve({ ...SUMMARY, report: { ...SUMMARY.report, images } }));
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionSummary } });
    const manifest: SessionReportAssetManifest = {
      inlined_bytes: 0, truncated: false,
      entries: [{ asset_id: 'asc_1', relative_path: 'a/screen.png', kind: 'Image', mime: 'image/png', size_bytes: 3, inline_base64: null, omitted_large_binary: false }],
    };
    render(<SummaryView {...props(SESSION)} apiBaseUrl="http://daemon.test" mediaReviewClient={{ getAssetDiffPair: vi.fn(), selectCandidate: vi.fn(), getSessionReportAssetManifest: vi.fn().mockResolvedValue(manifest) }} />);
    await screen.findByTestId('summary-media-thumbnails');
    expect(await screen.findByTestId('summary-shot-art_other')).toBeDefined();
    expect(screen.queryByTestId('summary-shot-art_img')).toBeNull();
  });

  it('shows each section the daemon computed, its screenshots, and copies its sanitized Markdown', async () => {
    installClients();
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    render(<SummaryView {...props(SESSION)} />);
    const sections: readonly (readonly [string, string])[] = [
      ['summary-outputs', 'Build · spec: Two forms checked'],
      ['summary-disagreements', 'C1: approved by Dev; not by QA (no test)'],
      ['summary-send-backs', 'C1 in round 2: add a test'],
      ['summary-fallbacks', 'Dev: meant claude · m1, ran codex · m2 (rate limit)'],
      ['summary-agents', 'Dev: 3 runs'],
      ['summary-deliveries', 'main at abc123def456'],
    ];
    for (const [id, text] of sections) expect((await screen.findByTestId(id)).textContent).toContain(text);
    // No "What changed" from saved code_diff artifacts, even from a daemon that still fills it.
    expect(screen.queryByTestId('summary-changes')).toBeNull();
    expect(screen.queryByText('What changed')).toBeNull();

    fireEvent.click(screen.getByTestId('summary-shot-art_img'));
    expect(screen.getByTestId('summary-shot-open').querySelector('img')?.getAttribute('src')).toBe('http://daemon.test/api/artifacts/art_img/content');
    fireEvent.click(screen.getByTestId('summary-shot-close'));
    expect(screen.queryByTestId('summary-shot-open')).toBeNull();

    fireEvent.click(screen.getByTestId('summary-copy-markdown'));
    await waitFor(() => { expect(writeText).toHaveBeenCalledWith(SUMMARY.markdown); });
  });

  it("shows the card's screenshots in the card's Review tab", async () => {
    installClients();
    const client = useSessionStore.getState().client;
    render(<CardDetailDrawer session={SESSION} card={CARD} client={client} artifactsClient={ARTIFACTS} invocations={[]} onInspectInvocation={() => {}} onClose={() => {}} initialTab="review" />);
    expect(await screen.findByTestId('card-detail-gallery')).toBeTruthy();
    expect(screen.getByTestId('card-detail-shot-art_img').textContent).toContain('screen.png');
  });

  it('opens the Summary once when the open session finishes', async () => {
    const onChangeTab = vi.fn<(tab: SessionViewTab) => void>();
    useSessionStore.setState({ sessions: [{ ...SESSION, status: 'Running' }] });
    render(<Live onChangeTab={onChangeTab} />);
    expect(onChangeTab).not.toHaveBeenCalledWith('summary');
    useSessionStore.setState({ sessions: [{ ...SESSION, status: 'Completed' }] });
    await waitFor(() => { expect(onChangeTab).toHaveBeenCalledWith('summary'); });
    expect(onChangeTab.mock.calls.filter(([tab]) => tab === 'summary')).toHaveLength(1);
  });

  it('lists the report parts, leaves the unticked ones out, downloads and closes on Escape', async () => {
    const preview = vi.fn(() => Promise.resolve({ sections: [
      { part: 'summary' as const, items: 1, bytes: 900 }, { part: 'documents' as const, items: 2, bytes: 4096 }, { part: 'replay' as const, items: 7, bytes: 2048 },
    ] }));
    const write = vi.fn(() => Promise.resolve(new Blob(['<!DOCTYPE html>'], { type: 'text/html' })));
    const onSaved = vi.fn();
    const onClose = vi.fn();
    render(<ShareableReportModal open sessionId="ses_sum" preview={preview} write={write} onClose={onClose} onSaved={onSaved} />);
    expect((await screen.findByTestId('shareable-report-part-documents')).closest('label')?.textContent).toContain('2 · 4');
    fireEvent.click(screen.getByTestId('shareable-report-part-replay'));
    fireEvent.click(screen.getByTestId('shareable-report-download'));
    await waitFor(() => { expect(onSaved).toHaveBeenCalledWith('report-ses_sum.html'); });
    expect(write).toHaveBeenCalledWith('ses_sum', { exclude: ['replay'] });
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalled();
  });
});
