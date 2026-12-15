import type { ReactElement } from 'react';
import type { OutputRendererProps } from '@prometheon/contracts';
import { OutputFrame } from './OutputFrame';
import { renderPlainValue } from './PlainOutputRenderer';

export function VerdictOutputRenderer({ value, check, apiBaseUrl }: OutputRendererProps): ReactElement {
  return (
    <OutputFrame value={value} check={check} testId="output-renderer-verdict">
      {value !== null && value !== 'Skip' ? renderPlainValue(value, apiBaseUrl) : null}
    </OutputFrame>
  );
}

export default VerdictOutputRenderer;
