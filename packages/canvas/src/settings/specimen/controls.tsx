import type { ReactElement } from 'react';
import {
  THEME_PART_SIZES, THEME_PART_TONES, THEME_PART_VARIANTS,
} from '@prometheon/contracts';
import {
  Button, Field, FieldLabel, Input, NativeSelect, PromptTextarea,
  Select, SelectItem, Textarea, ToggleGroup, ToggleGroupItem, part, useI18n,
} from '@prometheon/ui';
import { useSpecimenMode } from '../specimenContext';
import type { SpecimenEntry } from '../specimenContext';

const noop = (): void => undefined;

function ControlsSpecimen(): ReactElement {
  const { t } = useI18n();
  const mode = useSpecimenMode();
  const action = t('themes.specimen.action');
  const placeholder = t('themes.specimen.placeholder');

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-1.5">
        {THEME_PART_VARIANTS.button.map((variant) => (
          <Button key={variant} variant={variant} size="sm">{variant}</Button>
        ))}
        <Button variant="primary" size="sm" disabled>disabled</Button>
        <Button variant="secondary" size="sm" ariaPressed>pressed</Button>
        <Button variant="outline" size="sm" ariaBusy>busy</Button>
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        {THEME_PART_SIZES.button.map((size) => (
          <Button key={size} variant="secondary" size={size}>{size.startsWith('icon') ? '+' : size}</Button>
        ))}
      </div>
      <div className="grid grid-cols-2 gap-2">
        <Field>
          <FieldLabel>{t('themes.specimen.field')}</FieldLabel>
          <Input placeholder={placeholder} defaultValue={action} />
        </Field>
        <Field invalid>
          <FieldLabel>{placeholder}</FieldLabel>
          <Input placeholder={placeholder} ariaInvalid defaultValue="!" />
        </Field>
        <Select value="a" onValueChange={noop}>
          <SelectItem value="a">{t('themes.specimen.item', { n: 1 })}</SelectItem>
        </Select>
        <NativeSelect id={`${mode}-specimen-native`} label={t('themes.specimen.field')} value="a" onChange={noop} options={[{ value: 'a', label: t('themes.specimen.item', { n: 1 }) }]} disabled />
        <Textarea rows={2} placeholder={placeholder} defaultValue={t('themes.specimen.body')} />
        <PromptTextarea id={`${mode}-specimen-prompt`} label={t('themes.specimen.field')} value="{{brief}}" onChange={noop} variables={['{{brief}}']} />
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {THEME_PART_SIZES['toggle-group'].map((size) => (
          <ToggleGroup key={size} value="a" onValueChange={noop} size={size}>
            <ToggleGroupItem value="a">A</ToggleGroupItem>
            <ToggleGroupItem value="b" disabled>B</ToggleGroupItem>
          </ToggleGroup>
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-3 text-xs">
        <span {...part('checkbox', { state: 'checked' })} className="inline-flex size-4 items-center justify-center rounded-xs border border-primary bg-primary text-primary-foreground">✓</span>
        <span {...part('checkbox')} className="inline-flex size-4 rounded-xs border border-input bg-field" />
        <span {...part('radio', { state: 'checked' })} className="inline-flex size-4 items-center justify-center rounded-full border border-primary bg-field">
          <span className="size-2 rounded-full bg-primary" />
        </span>
        <span {...part('radio', { state: 'invalid' })} className="inline-flex size-4 rounded-full border border-destructive bg-field" />
        <span {...part('switch', { state: 'checked' })} className="inline-flex h-5 w-9 items-center justify-end rounded-pill bg-primary p-0.5">
          <span {...part('switch-thumb', { state: 'checked' })} className="size-4 rounded-full bg-primary-foreground" />
        </span>
        <span {...part('switch', { state: 'disabled' })} className="inline-flex h-5 w-9 items-center rounded-pill bg-muted p-0.5 opacity-50">
          <span {...part('switch-thumb', { state: 'disabled' })} className="size-4 rounded-full bg-card" />
        </span>
        <a {...part('link')} href="#specimen" className="text-primary underline-offset-4 hover:underline">{action}</a>
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        {THEME_PART_TONES.chip.map((tone) => (
          <span key={tone} {...part('chip', { tone })} className="inline-flex items-center rounded-sm border border-border bg-secondary px-2 py-0.5 text-2xs text-secondary-foreground">{tone}</span>
        ))}
      </div>
      <div className="flex flex-col gap-1">
        {(['current', 'selected', 'attention'] as const).map((state) => (
          <div key={state} {...part('row', { state })} className="flex items-center justify-between rounded-md border border-border bg-card px-2.5 py-1.5 text-xs">
            <span>{t('themes.specimen.item', { n: state === 'current' ? 1 : state === 'selected' ? 2 : 3 })}</span>
            <span className="font-mono text-2xs text-muted-foreground">{state}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'controls',
  title: 'Controls',
  order: 10,
  parts: [
    'button', 'field', 'field-label', 'toggle-group', 'toggle-item',
    'checkbox', 'radio', 'switch', 'switch-thumb', 'link', 'row', 'chip',
  ],
  render: (): ReactElement => <ControlsSpecimen />,
};
