import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { createCommandDisplay } from './HarnessScreenShell';

export function OpenCodeScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const OPENCODE_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/status': createCommandDisplay({ testId: 'opencode-status-display', badgeLabel: 'Runtime Status', preferredKinds: ['facts', 'text'] }),
  '/usage': createCommandDisplay({ testId: 'opencode-usage-display', badgeLabel: 'Usage & Tokens', preferredKinds: ['meters', 'facts'] }),
  '/models': createCommandDisplay({ testId: 'opencode-models-display', badgeLabel: 'Available Models', preferredKinds: ['table', 'facts'] }),
  '/sessions': createCommandDisplay({ testId: 'opencode-sessions-display', badgeLabel: 'Stored Sessions', preferredKinds: ['table', 'facts'] }),
};

export const openCodeHarnessScreenModule: HarnessScreenModule = {
  Screen: OpenCodeScreen,
  commandDisplays: OPENCODE_COMMAND_DISPLAYS,
};
