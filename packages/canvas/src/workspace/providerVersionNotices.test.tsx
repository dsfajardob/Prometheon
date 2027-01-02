import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { ProviderVersionNotices } from './ProviderVersionNotices';

describe('PROVIDER-05 checked-version notices (1440x900)', () => {
  afterEach(cleanup);

  it('lists only CLIs with a version notice, without blocking anything', () => {
    render(
      <ProviderVersionNotices
        entries={[
          { id: 'A', displayName: 'Cli A', versionNotice: 'Version 3.0 was not checked (>=2.1 <3).' },
          { id: 'B', displayName: 'Cli B', versionNotice: null },
        ]}
      />,
    );
    expect(screen.getByTestId('provider-version-notice-A').textContent).toBe(
      'Cli A: Version 3.0 was not checked (>=2.1 <3).',
    );
    expect(screen.queryByTestId('provider-version-notice-B')).toBeNull();
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('renders nothing when every CLI is within its checked range', () => {
    const { container } = render(
      <ProviderVersionNotices entries={[{ id: 'B', displayName: 'Cli B', versionNotice: null }]} />,
    );
    expect(container.innerHTML).toBe('');
  });
});
