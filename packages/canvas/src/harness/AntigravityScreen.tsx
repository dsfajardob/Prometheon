import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { ANTIGRAVITY_COMMAND_DISPLAYS } from './antigravityCommandDisplays';

export function AntigravityScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const antigravityHarnessScreenModule: HarnessScreenModule = {
  Screen: AntigravityScreen,
  commandDisplays: ANTIGRAVITY_COMMAND_DISPLAYS,
};
