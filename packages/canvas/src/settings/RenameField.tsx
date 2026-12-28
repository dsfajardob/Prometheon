import { useState } from 'react';
import type { ReactElement } from 'react';
import { part, useI18n } from '@prometheon/ui';

export interface RenameFieldProps {
  readonly value: string;
  readonly label: string;
  readonly testId: string;
  /** Saves the name; answers the daemon's refusal (a taken name), or null when saved. */
  readonly onSave: (name: string) => Promise<string | null>;
  readonly onDone: () => void;
  readonly className?: string | undefined;
}

/** A name edited in place: Enter saves, Escape or leaving the field keeps the old name. */
export function RenameField(props: RenameFieldProps): ReactElement {
  const { value, label, testId, onSave, onDone, className } = props;
  const [draft, setDraft] = useState<string>(value);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const { t } = useI18n();

  const save = (): void => {
    const name = draft.trim();
    if (name.length === 0) { setError(t('rename.required')); return; }
    if (name === value) { onDone(); return; }
    setSaving(true);
    void onSave(name).catch((err: unknown) => (err instanceof Error ? err.message : String(err))).then((refusal) => {
      setSaving(false);
      if (refusal === null) onDone();
      else setError(refusal);
    });
  };

  return (
    <span className={`flex min-w-0 flex-col gap-0.5 ${className ?? ''}`}>
      <input
        {...part('field', { size: 'sm', state: { invalid: error !== null } })}
        type="text"
        aria-label={label}
        data-testid={testId}
        value={draft}
        disabled={saving}
        autoFocus
        aria-invalid={error !== null}
        onChange={(e): void => { setDraft(e.currentTarget.value); setError(null); }}
        onKeyDown={(e): void => {
          if (e.key === 'Enter') { e.preventDefault(); save(); } else if (e.key === 'Escape') { e.preventDefault(); onDone(); }
        }}
        onBlur={(): void => { if (!saving && error === null) onDone(); }}
        className="h-8 min-w-0 rounded-md border border-input bg-field px-2.5 text-sm font-semibold text-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
      />
      {error !== null ? <span role="alert" data-testid={`${testId}-error`} className="text-2xs text-status-error">{error}</span> : null}
    </span>
  );
}
