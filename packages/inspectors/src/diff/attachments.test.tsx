import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AttachmentHostContext } from '@prometheon/ui';
import type { AttachmentHost } from '@prometheon/ui';
import { InlineCommentComposer } from './InlineCommentThread';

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
});
