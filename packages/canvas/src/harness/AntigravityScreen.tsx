import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { createCommandDisplay } from './HarnessScreenShell';
import { ANTIGRAVITY_COMMAND_DISPLAYS } from './antigravityCommandDisplays';

export function AntigravityScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const antigravityHarnessScreenModule: HarnessScreenModule = {
  Screen: AntigravityScreen,
  commandDisplays: {
    ...ANTIGRAVITY_COMMAND_DISPLAYS,
    '/status': createCommandDisplay({ testId: 'antigravity-status-display', badgeLabel: 'Session & Quota', preferredKinds: ['facts', 'meters'] }),
    '/nano-banana': createCommandDisplay({ testId: 'antigravity-nano-banana-display', badgeLabel: 'Nano Banana Asset Gen', preferredKinds: ['facts', 'text'] }),
  },
};
