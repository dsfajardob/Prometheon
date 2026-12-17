import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { LogLineEntry } from '@prometheon/contracts';
import { UnknownEventsNotice, summarizeUnknownEvents } from './UnknownEventsNotice';

function line(text: string, stream: LogLineEntry['stream'] = 'System'): LogLineEntry {
  return { stream, text, timestampUnixMs: 0 };
}

describe('PROVIDER-05 unknown-event warning (1440x900)', () => {
  afterEach(cleanup);

  it.each([
    [[line('plain output')], null],
    [[line('[harness] 9 unknown stream event(s): fake=9', 'Stdout')], null],
    [
      [line('[harness] 2 unknown stream event(s): ping=1, rate=1; samples: {"t":"a | b"} | {"type":"rate"}')],
      { count: 2, kinds: [['ping', 1], ['rate', 1]], samples: ['{"t":"a | b"} | {"type":"rate"}'] },
    ],
    [
      [line('[harness] 1 unknown stream event(s): ping=1'), line('[harness] 3 unknown stream event(s): ping=3')],
      { count: 4, kinds: [['ping', 4]], samples: [] },
    ],
  ] as const)('summarizes %#', (logs, expected) => {
    expect(summarizeUnknownEvents(logs)).toEqual(expected);
  });

  it('shows the count and expands to the details', () => {
    render(
      <UnknownEventsNotice
        logs={[line('[harness] 3 unknown stream event(s): ping=2, rate=1; samples: {"type":"ping"}')]}
      />,
    );
    const notice = screen.getByTestId('inspector-unknown-events');
    expect(notice.textContent).toContain('This CLI said 3 things the app does not know');
    fireEvent.click(screen.getByText(/the app does not know/));
    expect(notice.hasAttribute('open')).toBe(true);
    expect(notice.textContent).toContain('rate');
    expect(notice.textContent).toContain('{"type":"ping"}');
  });

  it('renders nothing without unknown events', () => {
    const { container } = render(<UnknownEventsNotice logs={[line('ok')]} />);
    expect(container.innerHTML).toBe('');
  });
});
