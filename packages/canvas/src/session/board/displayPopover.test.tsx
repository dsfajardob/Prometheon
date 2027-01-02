import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useBoardDisplay } from './BoardToolbar';
import { DisplayPopover } from './DisplayPopover';
import { BOARD_DISPLAY_KEY, DEFAULT_BOARD_DISPLAY } from './types';
import type { BoardDisplay } from './types';

afterEach(() => {
  cleanup();
  localStorage.clear();
});

function Open(props: { readonly display?: BoardDisplay; readonly severalFolders?: boolean; readonly onChange: (next: BoardDisplay) => void }): ReactElement {
  return <DisplayPopover display={props.display ?? DEFAULT_BOARD_DISPLAY} onDisplayChange={props.onChange} severalFolders={props.severalFolders ?? false} open onOpenChange={() => undefined} />;
}

/** The popover with the choices kept as the Board keeps them, and a probe of what the Board would draw. */
function Kept(): ReactElement {
  const [display, setDisplay] = useBoardDisplay();
  const [open, setOpen] = useState(true);
  return (
    <>
      <DisplayPopover display={display} onDisplayChange={setDisplay} severalFolders open={open} onOpenChange={setOpen} />
      <output data-testid="probe">{`${display.groupBy}|${display.orderBy}|${display.props.criteria ? 'criteria' : 'no-criteria'}|${display.hiddenStages.join(',')}`}</output>
    </>
  );
}

const options = (testId: string): string[] => Array.from(screen.getByTestId(testId).querySelectorAll('option')).map((o) => o.value);

describe('DisplayPopover', () => {
  it('calls back with the one change each control makes', () => {
    const onChange = vi.fn<(next: BoardDisplay) => void>();
    render(<Open onChange={onChange} />);
    fireEvent.change(screen.getByTestId('board-display-group'), { target: { value: 'agent' } });
    expect(onChange).toHaveBeenLastCalledWith({ ...DEFAULT_BOARD_DISPLAY, groupBy: 'agent' });
    fireEvent.change(screen.getByTestId('board-display-order'), { target: { value: 'key' } });
    expect(onChange).toHaveBeenLastCalledWith({ ...DEFAULT_BOARD_DISPLAY, orderBy: 'key' });
    fireEvent.click(screen.getByTestId('board-display-empty-stages'));
    expect(onChange).toHaveBeenLastCalledWith({ ...DEFAULT_BOARD_DISPLAY, showEmptyStages: false });
    fireEvent.click(screen.getByTestId('board-display-prop-criteria'));
    expect(onChange).toHaveBeenLastCalledWith({ ...DEFAULT_BOARD_DISPLAY, props: { ...DEFAULT_BOARD_DISPLAY.props, criteria: false } });
    fireEvent.click(screen.getByTestId('board-display-prop-size'));
    expect(onChange).toHaveBeenLastCalledWith({ ...DEFAULT_BOARD_DISPLAY, props: { ...DEFAULT_BOARD_DISPLAY.props, size: true } });
    expect(onChange).toHaveBeenCalledTimes(5);
  });

  it('shows what is on: pressed properties; the stages are hidden from their columns and the tray, not here', () => {
    render(<Open display={{ ...DEFAULT_BOARD_DISPLAY, hiddenStages: ['Blocked'] }} onChange={() => undefined} />);
    expect(screen.getByTestId('board-display-prop-key').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('board-display-prop-size').getAttribute('aria-pressed')).toBe('false');
    expect(screen.queryAllByTestId(/^board-display-stage-/u)).toEqual([]);
  });

  it('offers Reset only when something differs from the defaults', () => {
    const onChange = vi.fn<(next: BoardDisplay) => void>();
    render(<Open onChange={onChange} />);
    expect(screen.queryByTestId('board-display-reset')).toBeNull();
    cleanup();
    render(<Open display={{ ...DEFAULT_BOARD_DISPLAY, orderBy: 'age' }} onChange={onChange} />);
    fireEvent.click(screen.getByTestId('board-display-reset'));
    expect(onChange).toHaveBeenCalledWith(DEFAULT_BOARD_DISPLAY);
    cleanup();
    // A stage hidden from its column is not a Display choice: no Reset for it, and Reset keeps it hidden.
    render(<Open display={{ ...DEFAULT_BOARD_DISPLAY, hiddenStages: ['Done'] }} onChange={onChange} />);
    expect(screen.queryByTestId('board-display-reset')).toBeNull();
    cleanup();
    render(<Open display={{ ...DEFAULT_BOARD_DISPLAY, orderBy: 'age', hiddenStages: ['Done'] }} onChange={onChange} />);
    fireEvent.click(screen.getByTestId('board-display-reset'));
    expect(onChange).toHaveBeenLastCalledWith({ ...DEFAULT_BOARD_DISPLAY, hiddenStages: ['Done'] });
  });

  it('offers grouping by folder only when the session works in several folders', () => {
    render(<Open onChange={() => undefined} />);
    expect(options('board-display-group')).toEqual(['none', 'agent', 'round']);
    cleanup();
    render(<Open severalFolders onChange={() => undefined} />);
    expect(options('board-display-group')).toEqual(['none', 'agent', 'round', 'folder']);
    cleanup();
    // A folder grouping kept from another session reads as no grouping here.
    render(<Open display={{ ...DEFAULT_BOARD_DISPLAY, groupBy: 'folder' }} onChange={() => undefined} />);
    expect(screen.getByTestId<HTMLSelectElement>('board-display-group').value).toBe('none');
  });

  it('keeps the choices for every session in this browser, across a remount', () => {
    const first = render(<Kept />);
    fireEvent.change(screen.getByTestId('board-display-group'), { target: { value: 'round' } });
    fireEvent.click(screen.getByTestId('board-display-prop-criteria'));
    expect(screen.getByTestId('probe').textContent).toBe('round|plan|no-criteria|');
    first.unmount();
    render(<Kept />);
    expect(screen.getByTestId('probe').textContent).toBe('round|plan|no-criteria|');
    expect(localStorage.getItem(BOARD_DISPLAY_KEY)).toContain('"groupBy":"round"');
    fireEvent.click(screen.getByTestId('board-display-reset'));
    expect(screen.getByTestId('probe').textContent).toBe('none|plan|criteria|');
  });
});
