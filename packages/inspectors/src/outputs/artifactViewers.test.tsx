import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ArtifactRecord, ArtifactType } from '@prometheon/contracts';
import { ArtifactPreviewDrawer } from './ArtifactPreviewDrawer';
import { MarkdownDocumentViewer } from './MarkdownDocumentViewer';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function artifact(id: string, type: ArtifactType, mime: string, name: string): ArtifactRecord {
  return {
    id, session_id: 'session-1', turn_id: 'turn-1', producer: 'writer', iteration: 2, name,
    relative_path: `.prometheon/artifacts/${name}`, type, mime, blake3_hash: 'abc',
    size_bytes: 10, created_at_utc_ms: 1_700_000_000_000,
  };
}

describe('artifact viewers at 1440x900', () => {
  it('navigates the markdown heading outline', () => {
    expect(window.innerWidth).toBe(1440);
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    render(<MarkdownDocumentViewer markdown={'# Plan\n\nSee [docs](https://example.com) and *notes*.\n\n## Risks\n\n- one\n- two\n\n<script>x</script>'} />);
    fireEvent.click(screen.getByTestId('markdown-outline-risks'));
    expect(scroll).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('markdown-outline-risks').getAttribute('data-active')).toBe('true');
    expect(screen.getByRole('link', { name: 'docs' }).getAttribute('rel')).toBe('noopener noreferrer');
    expect(document.querySelector('script')).toBeNull();
  });

  it('renders code_diff artifacts with the shared diff viewer and other formats as downloads', async () => {
    const records = [
      artifact('d1', 'code_diff', 'text/x-diff', 'change.patch'),
      artifact('h1', 'attachment', 'text/html', 'page.html'),
    ];
    const loadText = vi.fn((): Promise<string> => Promise.resolve('diff --git a/x b/x\n--- a/x\n+++ b/x\n+new\n-old\n'));
    render(<ArtifactPreviewDrawer artifacts={records} contentUrl={(id) => `/api/artifacts/${id}/content`} loadText={loadText} />);
    expect(screen.getByTestId('artifact-row-d1').textContent).toContain('iteration 2');

    fireEvent.click(screen.getByTestId('artifact-row-d1'));
    expect((await screen.findByTestId('diff-stat-d1')).textContent).toContain('+1');
    expect(screen.getByTestId('diff-preview-d1').textContent).toContain('-old');

    fireEvent.click(screen.getByTestId('artifact-row-h1'));
    expect(screen.getByTestId('artifact-download-fallback')).toBeDefined();
    expect(screen.getByTestId('artifact-download-h1').getAttribute('href')).toBe('/api/artifacts/h1/content?download=1');
    expect(loadText).toHaveBeenCalledTimes(1);
  });
});
