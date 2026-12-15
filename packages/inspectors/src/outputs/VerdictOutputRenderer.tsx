import type { ReactElement } from 'react';
import type { OutputRendererProps } from '@prometheon/contracts';
import { JsonBlock, OutputFrame, ProseBlock } from './OutputFrame';

export function VerdictOutputRenderer({ value, check }: OutputRendererProps): ReactElement {
  return (
    <OutputFrame value={value} check={check} testId="output-renderer-verdict">
      {value !== null && value !== 'Skip' && 'Text' in value ? (
        <ProseBlock text={value.Text} />
      ) : value !== null && value !== 'Skip' && 'Json' in value ? (
        <JsonBlock value={value.Json} />
      ) : null}
    </OutputFrame>
  );
}

export default VerdictOutputRenderer;
