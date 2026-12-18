import { useEffect, useId, useRef } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { SettingSource } from '@prometheon/contracts';
import { Button } from './Button';
import { FieldErrorText } from './FieldErrorText';

export interface SettingRowProps {
  readonly label: string;
  readonly description?: string | undefined;
  /** The one control of the row. */
  readonly children: ReactNode;
  /** Where the value in force comes from. */
  readonly source: SettingSource;
  /** True when the row edits a project's value; the row then names its source. */
  readonly inProject?: boolean | undefined;
  /** Clears the value of the layer being edited; offered only when that layer set it. */
  readonly onReset?: (() => void) | undefined;
  readonly error?: string | null | undefined;
  /** The search picked this row: scroll it into view and focus it. */
  readonly focused?: boolean | undefined;
  readonly testId: string;
}

/** One setting: label and description on the left, its control on the right, no box of its own. */
export function SettingRow(props: SettingRowProps): ReactElement {
  const { label, description, children, source, inProject = false, onReset, error, focused = false, testId } = props;
  const rowRef = useRef<HTMLDivElement>(null);
  const labelId = useId();

  useEffect(() => {
    const row = rowRef.current;
    if (!focused || row === null) return;
    row.scrollIntoView?.({ block: 'center' });
    row.focus({ preventScroll: true });
  }, [focused]);

  const sourceText = !inProject || source === 'app_default' ? null : source === 'project' ? 'Set for this project' : 'From your settings';
  const ownLayer = inProject ? 'project' : 'user';
  const canReset = onReset !== undefined && source === ownLayer;

  return (
    <div
      ref={rowRef}
      tabIndex={-1}
      role="group"
      aria-labelledby={labelId}
      data-testid={testId}
      data-source={source}
      className="flex items-start justify-between gap-6 rounded-md py-3 outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <div className="min-w-0 flex-1">
        <p id={labelId} className="text-sm font-medium text-foreground">{label}</p>
        {description !== undefined ? <p className="mt-0.5 text-xs text-muted-foreground">{description}</p> : null}
        {sourceText !== null ? (
          <p className="mt-1 text-xs text-muted-foreground" data-testid={`${testId}-source`}>{sourceText}</p>
        ) : null}
      </div>
      <div className="flex shrink-0 flex-col items-end">
        <div className="flex items-center gap-2">
          {children}
          {canReset ? (
            <Button variant="ghost" size="xs" onClick={onReset} testId={`${testId}-reset`} ariaLabel={`Reset ${label}`}>
              Reset
            </Button>
          ) : null}
        </div>
        <FieldErrorText message={error} testId={`${testId}-error`} />
      </div>
    </div>
  );
}
