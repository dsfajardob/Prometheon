import { useEffect, useId, useRef } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { SettingSource } from '@prometheon/contracts';
import { Button } from './Button';
import { FieldErrorText } from './FieldErrorText';
import { useI18n } from './i18n';

/** Spread onto the row's control so it takes the row's label as its name and the row's text as its description. */
export interface SettingRowControlProps {
  readonly id: string;
  readonly 'aria-labelledby': string;
  readonly 'aria-describedby': string | undefined;
}

export interface SettingRowProps {
  readonly label: string;
  readonly description?: string | undefined;
  /** The one control of the row; as a function it receives the ids that link it to the row's label and text. */
  readonly children: ReactNode | ((control: SettingRowControlProps) => ReactNode);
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
  const { t } = useI18n();
  const rowRef = useRef<HTMLDivElement>(null);
  const baseId = useId();
  const labelId = `${baseId}-label`;
  const controlId = `${baseId}-control`;

  useEffect(() => {
    const row = rowRef.current;
    if (!focused || row === null) return;
    row.scrollIntoView?.({ block: 'center' });
    row.focus({ preventScroll: true });
  }, [focused]);

  const sourceText = !inProject || source === 'app_default' ? null : t(source === 'project' ? 'ui.setting.fromProject' : 'ui.setting.fromUser');
  const ownLayer = inProject ? 'project' : 'user';
  const canReset = onReset !== undefined && source === ownLayer;
  const hasError = error !== undefined && error !== null && error.trim().length > 0;
  const describedBy = [
    description !== undefined ? `${baseId}-description` : null,
    sourceText !== null ? `${baseId}-source` : null,
    hasError ? `${baseId}-error` : null,
  ].filter((id): id is string => id !== null).join(' ');
  const control: SettingRowControlProps = {
    id: controlId,
    'aria-labelledby': labelId,
    'aria-describedby': describedBy.length > 0 ? describedBy : undefined,
  };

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
        <label id={labelId} htmlFor={controlId} className="block text-sm font-medium text-foreground">{label}</label>
        {description !== undefined ? <p id={`${baseId}-description`} className="mt-0.5 text-xs text-muted-foreground">{description}</p> : null}
        {sourceText !== null ? (
          <p id={`${baseId}-source`} className="mt-1 text-xs text-muted-foreground" data-testid={`${testId}-source`}>{sourceText}</p>
        ) : null}
      </div>
      <div className="flex shrink-0 flex-col items-end">
        <div className="flex items-center gap-2">
          {typeof children === 'function' ? children(control) : children}
          {canReset ? (
            <Button variant="ghost" size="xs" onClick={onReset} testId={`${testId}-reset`} ariaLabel={t('ui.setting.resetLabel', { label })}>
              {t('ui.setting.reset')}
            </Button>
          ) : null}
        </div>
        <FieldErrorText id={`${baseId}-error`} message={error} testId={`${testId}-error`} />
      </div>
    </div>
  );
}
