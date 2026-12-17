import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { createCommandDisplay } from './HarnessScreenShell';

export function ClaudeCodeScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const CLAUDE_CODE_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/status': createCommandDisplay({ testId: 'claudecode-status-display', badgeLabel: 'Session & Auth', preferredKinds: ['facts', 'text'] }),
  '/usage': createCommandDisplay({ testId: 'claudecode-usage-display', badgeLabel: 'Rate Windows', preferredKinds: ['meters', 'facts'] }),
  '/cost': createCommandDisplay({ testId: 'claudecode-cost-display', badgeLabel: 'Token Cost', preferredKinds: ['facts', 'table'] }),
  '/doctor': createCommandDisplay({ testId: 'claudecode-doctor-display', badgeLabel: 'Doctor Diagnostics', preferredKinds: ['facts', 'table', 'text'] }),
  '/mcp': createCommandDisplay({ testId: 'claudecode-mcp-display', badgeLabel: 'MCP Servers', preferredKinds: ['table', 'facts'] }),
};

export const claudeCodeHarnessScreenModule: HarnessScreenModule = {
  Screen: ClaudeCodeScreen,
  commandDisplays: CLAUDE_CODE_COMMAND_DISPLAYS,
};
