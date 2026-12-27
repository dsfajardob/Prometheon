import type { ReactElement } from 'react';
import { ALL_DATA_FIELD_TYPES } from '@prometheon/contracts';
import type { DataFieldDef, DataFieldType } from '@prometheon/contracts';
import { Button } from './Button';
import { FieldErrorText } from './FieldErrorText';
import { getLocale, translate, useI18n } from './i18n';
import type { Locale } from './i18n';
import { Input, Select, SelectItem } from './ShadcnInputs';

/** A field type's name, as a person reads it. */
export function dataFieldTypeLabel(type: DataFieldType, locale: Locale = getLocale()): string {
  return translate(locale, `ui.dataFieldType.${type}`);
}

export interface DataFieldsMarkInfo {
  readonly label: string;
  readonly title: string | undefined;
}

export function formatDataFieldsMark(
  fields: readonly DataFieldDef[] | null | undefined,
): DataFieldsMarkInfo {
  const locale = getLocale();
  if (fields === undefined || fields === null || fields.length === 0) {
    return { label: translate(locale, 'ui.dataFields.any'), title: undefined };
  }
  const count = fields.length;
  const label = count === 1 ? translate(locale, 'ui.dataFields.one') : translate(locale, 'ui.dataFields.count', { count });
  const title = fields
    .map((field) => {
      const name = field.name.trim().length > 0 ? field.name.trim() : translate(locale, 'ui.dataFields.unnamed');
      return `${name} (${dataFieldTypeLabel(field.field_type, locale).toLocaleLowerCase(locale)})`;
    })
    .join(', ');
  return { label, title };
}

export interface DataFieldsEditorProps {
  readonly fields: readonly DataFieldDef[];
  readonly submitting: boolean;
  readonly emptyHint?: string | undefined;
  readonly getFieldError: (field: string) => string | undefined;
  readonly onChange: (nextFields: readonly DataFieldDef[]) => void;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function DataFieldsEditor(props: DataFieldsEditorProps): ReactElement {
  const {
    fields,
    submitting,
    emptyHint,
    getFieldError,
    onChange,
    clearLocalErrors,
  } = props;
  const { locale, t } = useI18n();

  function updateField(index: number, patch: Partial<DataFieldDef>): void {
    onChange(fields.map((item, idx) => (idx === index ? { ...item, ...patch } : item)));
    clearLocalErrors([
      'output_contract.fields',
      `output_contract.fields[${String(index)}].name`,
      `output_contract.fields[${String(index)}].description`,
    ]);
  }

  return (
    <div data-testid="data-fields-editor" className="@container space-y-2.5">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium text-foreground">Fields</span>
        <Button
          type="button" variant="ghost" size="sm" disabled={submitting} testId="data-field-add-btn"
          onClick={(): void => {
            onChange([...fields, { name: '', field_type: 'text', required: true, description: null }]);
            clearLocalErrors(['output_contract.fields']);
          }}
        >
          <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" className="h-3.5 w-3.5">
            <path d="M8 3.25v9.5M3.25 8h9.5" />
          </svg>
          <span>{t('ui.dataFields.add')}</span>
        </Button>
      </div>
      {fields.length === 0 ? (
        <p className="text-[11px] leading-4 text-muted-foreground">{emptyHint ?? t('ui.dataFields.emptyHint')}</p>
      ) : (
        <div className="space-y-2">
          <div
            aria-hidden="true"
            className="grid grid-cols-[minmax(0,1fr)_8.5rem_auto_auto] gap-2 text-[11px] font-medium text-muted-foreground @xl:grid-cols-[minmax(0,10rem)_8.5rem_auto_minmax(0,1fr)_auto]"
          >
            <span>{t('ui.dataFields.nameHeader')}</span>
            <span>{t('ui.dataFields.typeHeader')}</span>
          </div>
          {fields.map((fieldDef, index) => {
            const nameKey = `output_contract.fields[${String(index)}].name`;
            const descKey = `output_contract.fields[${String(index)}].description`;
            const nameErr = getFieldError(nameKey);
            const descErr = getFieldError(descKey);
            return (
              <div key={index} data-testid={`data-field-row-${String(index)}`} className="space-y-1">
                <div className="grid grid-cols-[minmax(0,1fr)_8.5rem_auto_auto] items-center gap-2 @xl:grid-cols-[minmax(0,10rem)_8.5rem_auto_minmax(0,1fr)_auto]">
                  <Input
                    type="text" name={nameKey} ariaLabel={t('ui.dataFields.name', { n: index + 1 })}
                    testId={`data-field-name-${String(index)}`} disabled={submitting}
                    value={fieldDef.name} placeholder="field_name" ariaInvalid={nameErr !== undefined}
                    onChange={(e): void => { updateField(index, { name: e.currentTarget.value }); }}
                    className="font-mono"
                  />
                  <Select
                    ariaLabel={t('ui.dataFields.type', { n: index + 1 })} testId={`data-field-type-${String(index)}`}
                    disabled={submitting} value={fieldDef.field_type} className="w-full"
                    onValueChange={(raw): void => {
                      const nextType = ALL_DATA_FIELD_TYPES.find((type) => type === raw);
                      if (nextType !== undefined) updateField(index, { field_type: nextType });
                    }}
                  >
                    {ALL_DATA_FIELD_TYPES.map((value) => (
                      <SelectItem key={value} value={value}>{dataFieldTypeLabel(value, locale)}</SelectItem>
                    ))}
                  </Select>
                  <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-foreground">
                    <input
                      type="checkbox" data-testid={`data-field-required-${String(index)}`}
                      disabled={submitting} checked={fieldDef.required ?? true}
                      onChange={(e): void => { updateField(index, { required: e.currentTarget.checked }); }}
                      className="h-3.5 w-3.5 accent-primary"
                    />
                    <span>{t('ui.dataFields.required')}</span>
                  </label>
                  <Input
                    type="text" name={descKey} ariaLabel={t('ui.dataFields.description', { n: index + 1 })}
                    testId={`data-field-description-${String(index)}`} disabled={submitting}
                    value={fieldDef.description ?? ''} placeholder={t('ui.dataFields.descriptionPlaceholder')} ariaInvalid={descErr !== undefined}
                    onChange={(e): void => { const v = e.currentTarget.value; updateField(index, { description: v.length > 0 ? v : null }); }}
                    className="col-span-full row-start-2 @xl:col-span-1 @xl:row-start-1"
                  />
                  <Button
                    type="button" variant="ghost" size="icon-sm" disabled={submitting}
                    ariaLabel={t('ui.dataFields.remove', { n: index + 1 })} testId={`data-field-remove-${String(index)}`}
                    onClick={(): void => {
                      onChange(fields.filter((_, idx) => idx !== index));
                      clearLocalErrors(['output_contract.fields', nameKey, descKey]);
                    }}
                    className="col-start-4 row-start-1 @xl:col-start-5"
                  >
                    <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.5} strokeLinecap="round" strokeLinejoin="round" className="h-3.5 w-3.5">
                      <path d="M2.75 4.25h10.5M6 4.25V3a.75.75 0 0 1 .75-.75h2.5A.75.75 0 0 1 10 3v1.25M4.25 4.25l.6 8.25a1 1 0 0 0 1 .93h4.3a1 1 0 0 0 1-.93l.6-8.25" />
                    </svg>
                  </Button>
                </div>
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
