import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { copyText } from './clipboard';
import { Toaster, clearToasts } from './ShadcnOverlays';

describe('a copy button always answers', () => {
  afterEach(() => { cleanup(); clearToasts(); vi.unstubAllGlobals(); });

  it('says Copied when the clipboard took it, and how to copy by hand when it was refused', async () => {
    render(<Toaster />);
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal('navigator', { clipboard: { writeText } });
    await act(async () => { expect(await copyText('git config user.name')).toBe(true); });
    expect(writeText).toHaveBeenCalledWith('git config user.name');
    expect(screen.getByTestId('prometheon-toaster').textContent).toContain('Copied');

    vi.stubGlobal('navigator', { clipboard: { writeText: () => Promise.reject(new Error('denied')) } });
    await act(async () => { expect(await copyText('x')).toBe(false); });
    expect(screen.getByTestId('prometheon-toaster').textContent).toContain('Select the text and copy it with the keyboard');
  });
});
