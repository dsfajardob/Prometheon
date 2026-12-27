import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AppSettings } from '@prometheon/contracts';
import { SettingsGeneralPanel } from './SettingsGeneralPanel';

afterEach(cleanup);

const NO_CLIENT = {};

describe('Settings > General: Rounds kept in full', () => {
  it('shows 200 while the settings hold none, saves a number, goes back to 200 when emptied and refuses 0', async () => {
    let stored: AppSettings = {};
    const settingsClient = {
      getSettings: vi.fn(async () => stored),
      patchSettings: vi.fn(async (patch: AppSettings) => {
        const { kept_rounds: kept, ...rest } = { ...stored, ...patch };
        stored = kept == null ? rest : { ...rest, kept_rounds: kept };
        return stored;
      }),
    };
    render(<SettingsGeneralPanel client={NO_CLIENT} harnesses={[]} settingsClient={settingsClient} />);
    const field = await screen.findByTestId<HTMLInputElement>('settings-kept-rounds');
    await waitFor(() => { expect(field.value).toBe('200'); });

    const enter = (value: string): void => {
      fireEvent.change(field, { target: { value } });
      fireEvent.blur(field);
    };
    enter('50');
    await waitFor(() => { expect(settingsClient.patchSettings).toHaveBeenLastCalledWith({ kept_rounds: 50 }); });
    await waitFor(() => { expect(field.value).toBe('50'); });

    enter('');
    await waitFor(() => { expect(settingsClient.patchSettings).toHaveBeenLastCalledWith({ kept_rounds: null }); });
    await waitFor(() => { expect(field.value).toBe('200'); });

    enter('0');
    expect(screen.getByRole('alert').textContent).toBe('Rounds kept in full is a whole number of 2 or more.');
    enter('1');
    expect(screen.getByRole('alert').textContent).toBe('Rounds kept in full is a whole number of 2 or more.');
    expect(settingsClient.patchSettings).toHaveBeenCalledTimes(2);
    expect(field.value).toBe('200');
  });
});
