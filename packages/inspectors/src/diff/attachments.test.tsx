import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AttachmentHostContext } from '@prometheon/ui';
import type { AttachmentHost } from '@prometheon/ui';
import type { ReviewComment } from '@prometheon/contracts';
import { InlineCommentComposer, InlineCommentThread } from './InlineCommentThread';

const FORBIDDEN = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const HASH = 'b'.repeat(64);
const shot = (): File => new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'shot.png', { type: 'image/png' });
const paste = (target: Element): void => {
  const file = shot();
  fireEvent.paste(target, { clipboardData: { files: [file], items: [{ kind: 'file', getAsFile: () => file }], getData: () => '' } });
};

afterEach(() => { cleanup(); });

describe('a pasted picture in a review comment (1440x900)', () => {
  it('uploads it, shows a removable chip, sends it as a link, and needs a project', async () => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const host: AttachmentHost = { upload: vi.fn((file: File) => Promise.resolve({ hash: HASH, name: file.name })), url: (hash) => `/api/assets/${hash}` };
    const onSubmit = vi.fn(() => Promise.resolve());
    const composer = (value: AttachmentHost | null) => (
      <AttachmentHostContext value={value}>
        <InlineCommentComposer submitLabel="Comment" ariaLabel="Comment" onSubmit={onSubmit} onCancel={vi.fn()} />
      </AttachmentHostContext>
    );
    const { rerender } = render(composer(host));
    const box = screen.getByLabelText('Comment');
    paste(box);
    fireEvent.click(await screen.findByLabelText('Remove shot.png'));
    expect(screen.queryByTestId(`attachment-chip-${HASH}`)).toBeNull();
    paste(box);
    await screen.findByTestId(`attachment-chip-${HASH}`);
    expect(FORBIDDEN.test(screen.getByTestId('inline-comment-pictures').outerHTML)).toBe(false);
    fireEvent.change(box, { target: { value: 'Broken here' } });
    fireEvent.click(screen.getByRole('button', { name: 'Comment' }));
    await waitFor(() => { expect(onSubmit).toHaveBeenCalledWith(`Broken here\n![shot.png](cas:${HASH})`); });
    expect(host.upload).toHaveBeenCalledTimes(2);

    rerender(composer(null));
    paste(screen.getByLabelText('Comment'));
    expect(screen.getByTestId('inline-comment-pictures-notice').textContent).toBe('Open a project to attach pictures.');
  });

  it('draws a stored picture line of a comment and of its answer as the picture, and no other address', () => {
    const host: AttachmentHost = { upload: vi.fn(), url: (hash) => `/api/assets/${hash}` };
    const comment: ReviewComment = {
      id: 'cmt_1', session_id: 'ses_1', card_id: 'crd_1', folder_id: 'fld_1', commit_sha: 'b', path: 'a.txt', side: 'New', start_line: 1, end_line: 1, line_text: 'x',
      body: `Broken here\n![shot.png](cas:${HASH})\n![far](https://evil.example/x.png)`, state: 'Open', anchor_status: 'Anchored', created_at_ms: 1, updated_at_ms: 1,
      developer_answer: `Fixed\n![after.png](cas:${'c'.repeat(64)})`,
    };
    render(<AttachmentHostContext value={host}><InlineCommentThread comment={comment} /></AttachmentHostContext>);
    expect(screen.getByRole('img', { name: 'shot.png' }).getAttribute('src')).toBe(`/api/assets/${HASH}`);
    expect(screen.getByRole('img', { name: 'after.png' }).getAttribute('src')).toBe(`/api/assets/${'c'.repeat(64)}`);
    expect(screen.getAllByRole('img')).toHaveLength(2);
    expect(screen.getByTestId('comment-body-cmt_1').textContent).toContain('Broken here');
    expect(screen.getByTestId('comment-body-cmt_1').textContent).toContain('![far](https://evil.example/x.png)');
  });
});
