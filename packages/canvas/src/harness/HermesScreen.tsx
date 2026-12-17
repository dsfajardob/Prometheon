import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { createCommandDisplay } from './HarnessScreenShell';

export function HermesScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const HERMES_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/status': createCommandDisplay({ testId: 'hermes-status-display', badgeLabel: 'Hermes Status', preferredKinds: ['facts', 'text'] }),
  '/usage': createCommandDisplay({ testId: 'hermes-usage-display', badgeLabel: 'Usage & Quota', preferredKinds: ['meters', 'facts'] }),
  '/doctor': createCommandDisplay({ testId: 'hermes-doctor-display', badgeLabel: 'Hermes Doctor', preferredKinds: ['facts', 'table', 'text'] }),
};

export const hermesHarnessScreenModule: HarnessScreenModule = {
  Screen: HermesScreen,
  commandDisplays: HERMES_COMMAND_DISPLAYS,
};
