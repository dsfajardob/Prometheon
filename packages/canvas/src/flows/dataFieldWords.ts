import type { DataFieldFinding } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';

/** What is wrong with a data field (`dataFieldFindings`), in the language in force; names stay as written. */
export function dataFieldText(f: DataFieldFinding): string {
  const locale = getLocale();
  switch (f.code) {
    case 'none': return translate(locale, 'validation.dataField.none');
    case 'too_many': return translate(locale, 'validation.dataField.tooMany', { max: f.max });
    case 'name_invalid': return translate(locale, 'validation.dataField.nameInvalid', { name: f.name });
    case 'name_too_long': return translate(locale, 'validation.dataField.nameTooLong', { name: f.name, max: f.max });
    case 'name_reserved': return translate(locale, 'validation.dataField.nameReserved', { name: f.name });
    case 'name_taken': return translate(locale, 'validation.dataField.nameTaken', { name: f.name });
    case 'description_lines': return translate(locale, 'validation.dataField.descriptionLines');
    case 'description_too_long': return translate(locale, 'validation.dataField.descriptionTooLong', { name: f.name, max: f.max });
    default: return f satisfies never;
  }
}
