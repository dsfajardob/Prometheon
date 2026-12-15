import type { ReactElement } from 'react';
import type { DataFieldDef, DataFieldType } from '@prometheon/contracts';
import { Button, FieldErrorText } from '@prometheon/ui';
import { Plus, Trash2 } from 'lucide-react';
import { joinClassNames } from '../classNames';
import { INPUT_BASE_CLASS } from './shared';

const FIELD_TYPES: readonly { readonly value: DataFieldType; readonly label: string }[] = [
  { value: 'text', label: 'Text' },
  { value: 'number', label: 'Number' },
  { value: 'yes_no', label: 'Yes / No' },
  { value: 'list', label: 'List' },
  { value: 'object', label: 'Object' },
  { value: 'date_time', label: 'Date & time' },
];

function parseFieldType(raw: string): DataFieldType {
  switch (raw) {
    case 'number': case 'text': case 'yes_no': case 'list': case 'object': case 'date_time':
      return raw;
    default:
      return 'text';
  }
}

export interface DataFieldsEditorProps {
  readonly fields: readonly DataFieldDef[];
  readonly submitting: boolean;
  readonly getFieldError: (field: string) => string | undefined;
  readonly onChange: (nextFields: readonly DataFieldDef[]) => void;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function DataFieldsEditor(props: DataFieldsEditorProps): ReactElement {
  const { fields, submitting, getFieldError, onChange, clearLocalErrors } = props;
  const errClass = 'border-status-error/70 focus:border-status-error focus:ring-status-error/25';
  const okClass = 'border-input hover:border-border-strong';

  function updateField(index: number, patch: Partial<DataFieldDef>): void {
    onChange(fields.map((item, idx) => (idx === index ? { ...item, ...patch } : item)));
    clearLocalErrors([
      'output_contract.fields',
      `output_contract.fields[${String(index)}].name`,
      `output_contract.fields[${String(index)}].description`,
    ]);
  }

  return (
    <div data-testid="data-fields-editor" className="space-y-2.5">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="text-xs font-medium text-foreground">Data fields</span>
          <span className="text-[11px] tabular-nums text-muted-foreground">{String(fields.length)}</span>
        </div>
        <Button
          type="button" variant="ghost" size="sm" disabled={submitting} testId="data-field-add-btn"
          onClick={(): void => {
            onChange([...fields, { name: '', field_type: 'text', required: true, description: null }]);
            clearLocalErrors(['output_contract.fields']);
          }}
        >
          <Plus className="h-3.5 w-3.5" aria-hidden="true" />
          <span>Add field</span>
        </Button>
      </div>
      {fields.length === 0 ? (
        <p className="text-[11px] leading-4 text-muted-foreground">Declare at least one field for structured JSON output.</p>
      ) : (
        <div className="space-y-2">
          {fields.map((fieldDef, index) => {
            const nameKey = `output_contract.fields[${String(index)}].name`;
            const descKey = `output_contract.fields[${String(index)}].description`;
            const nameErr = getFieldError(nameKey);
            const descErr = getFieldError(descKey);
            return (
              <div key={index} data-testid={`data-field-row-${String(index)}`} className="space-y-1.5">
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-[minmax(0,1fr)_8.5rem_auto_auto] sm:items-center">
                  <input
                    type="text" name={nameKey} aria-label={`Field ${String(index + 1)} name`}
                    data-testid={`data-field-name-${String(index)}`} disabled={submitting}
                    value={fieldDef.name} placeholder="field_name" aria-invalid={nameErr !== undefined}
                    onChange={(e): void => { updateField(index, { name: e.currentTarget.value }); }}
                    className={joinClassNames(INPUT_BASE_CLASS, 'font-mono', nameErr !== undefined ? errClass : okClass)}
                  />
                  <select
                    aria-label={`Field ${String(index + 1)} type`} data-testid={`data-field-type-${String(index)}`}
                    disabled={submitting} value={fieldDef.field_type}
                    onChange={(e): void => { updateField(index, { field_type: parseFieldType(e.currentTarget.value) }); }}
                    className={joinClassNames(INPUT_BASE_CLASS, okClass)}
                  >
                    {FIELD_TYPES.map((opt) => (<option key={opt.value} value={opt.value}>{opt.label}</option>))}
                  </select>
                  <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-foreground">
                    <input
                      type="checkbox" data-testid={`data-field-required-${String(index)}`}
                      disabled={submitting} checked={fieldDef.required ?? true}
                      onChange={(e): void => { updateField(index, { required: e.currentTarget.checked }); }}
                      className="h-3.5 w-3.5 accent-primary"
                    />
                    <span>Required</span>
                  </label>
                  <Button
                    type="button" variant="ghost" size="icon-sm" disabled={submitting}
                    ariaLabel={`Remove field ${String(index + 1)}`} testId={`data-field-remove-${String(index)}`}
                    onClick={(): void => {
                      onChange(fields.filter((_, idx) => idx !== index));
                      clearLocalErrors(['output_contract.fields', nameKey, descKey]);
                    }}
                  >
                    <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                  </Button>
                </div>
                <input
                  type="text" name={descKey} aria-label={`Field ${String(index + 1)} description`}
                  data-testid={`data-field-description-${String(index)}`} disabled={submitting}
                  value={fieldDef.description ?? ''} placeholder="Short one-line description (optional)"
                  aria-invalid={descErr !== undefined}
                  onChange={(e): void => { const v = e.currentTarget.value; updateField(index, { description: v.length > 0 ? v : null }); }}
                  className={joinClassNames(INPUT_BASE_CLASS, descErr !== undefined ? errClass : okClass)}
                />
                <FieldErrorText id={`data-field-name-error-${String(index)}`} message={nameErr} />
                <FieldErrorText id={`data-field-description-error-${String(index)}`} message={descErr} />
              </div>
            );
          })}
        </div>
      )}
      <FieldErrorText id="agent-data-fields-error" message={getFieldError('output_contract.fields')} />
    </div>
  );
}
