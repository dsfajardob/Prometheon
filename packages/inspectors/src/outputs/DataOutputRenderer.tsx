import type { ReactElement } from 'react';
import type { OutputRendererProps } from '@prometheon/contracts';
import { ScrollArea } from '@prometheon/ui';
import { JsonBlock, OutputFrame } from './OutputFrame';

export function DataOutputRenderer({ value, check }: OutputRendererProps): ReactElement {
  return (
    <OutputFrame value={value} check={check} testId="output-renderer-data">
      {value !== null && value !== 'Skip' && 'Json' in value ? (
        <JsonBlock value={value.Json} />
      ) : value !== null && value !== 'Skip' && 'Text' in value ? (
        <ScrollArea className="max-h-96 rounded-md bg-muted/50 p-3">
          <p className="whitespace-pre-wrap break-words text-sm leading-relaxed text-foreground">
            {value.Text}
          </p>
        </ScrollArea>
      ) : null}
    </OutputFrame>
  );
}

export default DataOutputRenderer;
