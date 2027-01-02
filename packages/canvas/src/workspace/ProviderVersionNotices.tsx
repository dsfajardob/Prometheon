import type { ReactElement } from 'react';
import { Icon } from '@prometheon/ui';

export interface ProviderVersionNoticeEntry {
  readonly id: string;
  readonly displayName: string;
  readonly versionNotice: string | null;
}

/** Non-blocking notes for CLIs whose installed version is outside the range the app was checked with. */
export function ProviderVersionNotices(props: {
  readonly entries: readonly ProviderVersionNoticeEntry[];
}): ReactElement | null {
  const notices = props.entries.filter(
    (entry): entry is ProviderVersionNoticeEntry & { readonly versionNotice: string } =>
      entry.versionNotice !== null,
  );
  if (notices.length === 0) {
    return null;
  }
  return (
    <ul data-testid="provider-version-notices" className="space-y-0.5 text-xs text-status-warning">
      {notices.map((entry) => (
        <li
          key={entry.id}
          data-testid={`provider-version-notice-${entry.id}`}
          className="flex items-start gap-1.5"
        >
          <Icon name="alert-triangle" className="mt-0.5 h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>
            <span className="font-medium">{entry.displayName}</span>
            {`: ${entry.versionNotice}`}
          </span>
        </li>
      ))}
    </ul>
  );
}
