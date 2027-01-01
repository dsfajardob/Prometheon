import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ReviewerOverlay } from './ReviewerOverlay';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

afterEach(() => { cleanup(); });

describe('the reviewer as almost a page (1440x900)', () => {
  it('covers the window as a dialog; Escape and a click outside close it, but not while a comment is written or a dialog is open over it', () => {
    const opener = document.createElement('button');
    document.body.append(opener);
    opener.focus();
    const onClose = vi.fn();
    const view = render(
      <ReviewerOverlay title="Add the login form" subtitle="C-2" ariaLabel="Changes of C-2" onClose={onClose} testId="reviewer">
        <textarea aria-label="Comment" />
      </ReviewerOverlay>,
    );
    const panel = screen.getByTestId('reviewer');
    expect(panel.getAttribute('role')).toBe('dialog');
    expect(panel.getAttribute('aria-label')).toBe('Changes of C-2');
    expect(panel.contains(document.activeElement)).toBe(true);
    expect(panel.parentElement?.className).toContain('fixed inset-0');

    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Comment' }), { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();
    const over = document.createElement('div');
    over.setAttribute('role', 'alertdialog');
    document.body.append(over);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();
    over.remove();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: 'Close the review' }));
    fireEvent.click(panel);
    expect(onClose).toHaveBeenCalledTimes(2);
    const scrim = panel.parentElement ?? panel;
    // A press inside that ends on the margin (selecting code) is not a click outside.
    fireEvent.pointerDown(panel);
    fireEvent.click(scrim);
    expect(onClose).toHaveBeenCalledTimes(2);
    // A comment being written keeps the review open on a click outside and on Escape; Close still closes.
    const box = screen.getByRole<HTMLTextAreaElement>('textbox', { name: 'Comment' });
    fireEvent.change(box, { target: { value: 'Half a thought' } });
    fireEvent.pointerDown(scrim);
    fireEvent.click(scrim);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(2);
    fireEvent.change(box, { target: { value: '' } });
    fireEvent.pointerDown(scrim);
    fireEvent.click(scrim);
    expect(onClose).toHaveBeenCalledTimes(3);
    const classes = [...document.body.querySelectorAll('[class]')].map((el) => el.getAttribute('class') ?? '').filter((c) => FORBIDDEN.test(c));
    expect(classes).toEqual([]);
    view.unmount();
    expect(document.activeElement).toBe(opener);
    opener.remove();
  });
});
