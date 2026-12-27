import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { createCommandDisplay } from './HarnessScreenShell';

export function ClaudeCodeScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const CLAUDE_CODE_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/status': createCommandDisplay({ testId: 'claudecode-status-display', badgeLabel: 'harnessBadge.sessionAuth', preferredKinds: ['facts', 'text'] }),
  '/usage': createCommandDisplay({ testId: 'claudecode-usage-display', badgeLabel: 'harnessBadge.rateWindows', preferredKinds: ['meters', 'facts'] }),
  '/cost': createCommandDisplay({ testId: 'claudecode-cost-display', badgeLabel: 'harnessBadge.tokenCost', preferredKinds: ['facts', 'table'] }),
  '/doctor': createCommandDisplay({ testId: 'claudecode-doctor-display', badgeLabel: 'harnessBadge.doctor', preferredKinds: ['facts', 'table', 'text'] }),
  '/mcp': createCommandDisplay({ testId: 'claudecode-mcp-display', badgeLabel: 'harnessBadge.mcp', preferredKinds: ['table', 'facts'] }),
};

export const claudeCodeHarnessScreenModule: HarnessScreenModule = {
  Screen: ClaudeCodeScreen,
  commandDisplays: CLAUDE_CODE_COMMAND_DISPLAYS,
};
