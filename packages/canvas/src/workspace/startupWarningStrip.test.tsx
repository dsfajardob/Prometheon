import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { DaemonHealth, StartupWarning } from '@prometheon/contracts';
import type { EnvironmentApiClient } from '@prometheon/domain';
import { StartupWarningStrip } from './StartupWarningStrip';

function clientOf(warnings: readonly StartupWarning[]): Pick<EnvironmentApiClient, 'getHealth'> {
  const health: DaemonHealth = { status: 'ok', startup_warnings: [...warnings] };
  return { getHealth: (): Promise<DaemonHealth> => Promise.resolve(health) };
}

const inData: StartupWarning = { kind: 'data_dir_in_git_repo', message: 'The data folder is inside a Git repository.', path: '/repo/data' };

beforeEach(() => { window.localStorage.clear(); });
afterEach(() => { cleanup(); });

describe('StartupWarningStrip', () => {
  it('stays dismissed after a reload; another path or kind shows again', async () => {
    render(<StartupWarningStrip client={clientOf([inData])} />);
    expect((await screen.findByTestId('startup-warning-strip')).textContent).toContain('/repo/data');
    fireEvent.click(screen.getByTestId('startup-warning-dismiss'));
    expect(screen.queryByTestId('startup-warning-strip')).toBeNull();

    // A reload: a new strip reads the same warning and keeps it dismissed.
    cleanup();
    render(<StartupWarningStrip client={clientOf([inData])} />);
    await Promise.resolve();
    await Promise.resolve();
    expect(screen.queryByTestId('startup-warning-strip')).toBeNull();

    cleanup();
    const elsewhere: StartupWarning = { ...inData, path: '/other/data' };
    render(<StartupWarningStrip client={clientOf([inData, elsewhere])} />);
    const strip = await screen.findByTestId('startup-warning-strip');
    expect(strip.textContent).toContain('/other/data');
    expect(strip.textContent).not.toContain('/repo/data');
  });
});
