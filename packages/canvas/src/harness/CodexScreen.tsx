import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { createCommandDisplay } from './HarnessScreenShell';

export function CodexScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const CODEX_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/status': createCommandDisplay({ testId: 'codex-status-display', badgeLabel: 'Codex Status', preferredKinds: ['facts', 'text'] }),
  '/usage': createCommandDisplay({ testId: 'codex-usage-display', badgeLabel: 'Usage & Quota', preferredKinds: ['meters', 'facts'] }),
  '/diff': createCommandDisplay({ testId: 'codex-diff-display', badgeLabel: 'Worktree Diff', preferredKinds: ['diff', 'facts'], showDiffLineStats: true }),
  '/approvals': createCommandDisplay({ testId: 'codex-approvals-display', badgeLabel: 'Approval Policy', preferredKinds: ['facts', 'table'] }),
};

export const codexHarnessScreenModule: HarnessScreenModule = {
  Screen: CodexScreen,
  commandDisplays: CODEX_COMMAND_DISPLAYS,
};
