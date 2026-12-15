import type { ReactElement } from 'react';
import type { HarnessScreenModule, HarnessScreenProps } from '@prometheon/contracts';
import { ANTIGRAVITY_COMMAND_DISPLAYS } from './antigravityCommandDisplays';

export function AntigravityScreen(props: HarnessScreenProps): ReactElement | null {
  const { descriptor, detection } = props;
  const rows: { readonly label: string; readonly value: string; readonly mono: boolean }[] = [];

  const resolvedPath = detection.resolved_path?.trim() ?? '';
  if (resolvedPath.length > 0) rows.push({ label: 'Binary path', value: resolvedPath, mono: true });
  if (detection.login === 'signed_in' || detection.login === 'signed_out') {
    rows.push({ label: 'Account', value: detection.login === 'signed_in' ? 'Signed in' : 'Signed out', mono: false });
  }
  const usageCmd = descriptor.commands.find((c) => c.output_parser === 'usage' && c.args !== undefined && c.args !== null);
  if (usageCmd !== undefined) rows.push({ label: usageCmd.label, value: usageCmd.cli_args_preview, mono: true });
  if (rows.length === 0) return null;

  return (
    <section data-testid="antigravity-harness-screen" aria-label={`${descriptor.display_name} details`}>
      <dl className="grid grid-cols-1 gap-x-10 gap-y-2 sm:grid-cols-2">
        {rows.map((row) => (
          <div key={row.label} className="flex min-w-0 items-baseline justify-between gap-4">
            <dt className="shrink-0 text-xs text-muted-foreground">{row.label}</dt>
            <dd title={row.value} className={`min-w-0 truncate text-right text-xs text-foreground${row.mono ? ' font-mono' : ''}`}>
              {row.value}
            </dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

export const antigravityHarnessScreenModule: HarnessScreenModule = {
  Screen: AntigravityScreen,
  commandDisplays: ANTIGRAVITY_COMMAND_DISPLAYS,
};
