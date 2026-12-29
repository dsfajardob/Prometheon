import type { ReactElement } from 'react';
import type { RunOverrideKind } from '@prometheon/contracts';
import { Badge, getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The badge's test id slug and its words. */
function overrideLabel(kind: RunOverrideKind): readonly [string, MessageKey] {
  switch (kind) {
    case 'edited_brief':
    case 'edited_inputs':
      return ['edited-inputs', 'timeline.editedInputs'];
    case 'manual_output':
      return ['manual-output', 'timeline.manualOutput'];
    default:
      return kind satisfies never;
  }
}

/** What a person changed at a breakpoint; a hold released without a decision carries no audit. */
export function OverrideBadges(props: { readonly overrides: readonly RunOverrideKind[]; readonly testId: string }): ReactElement | null {
  const labels = [...new Map(props.overrides.map(overrideLabel))];
  if (labels.length === 0) return null;
  return (
    <>
      {labels.map(([slug, key]) => (
        <Badge key={slug} variant="outline" testId={`${props.testId}-${slug}`} title={tr('timeline.changedAtBreakpoint')}>
          {tr(key)}
        </Badge>
      ))}
    </>
  );
}
