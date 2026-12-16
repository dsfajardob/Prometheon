import type { ComponentType, ReactElement } from 'react';
import type { FlowValue, OutputRendererProps, Value } from '@prometheon/contracts';
import { Badge, ScrollArea } from '@prometheon/ui';
import { JsonBlock, OutputFrame } from './OutputFrame';
import { renderPlainValue } from './PlainOutputRenderer';

function isJsonObject(value: Value): value is { [key in string]: Value } {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function inferType(value: Value): string {
  if (value === null) return 'null';
  if (typeof value === 'boolean') return 'yes / no';
  if (typeof value === 'number') return 'number';
  if (typeof value === 'string') return 'text';
  return Array.isArray(value) ? 'list' : 'object';
}

function formatCell(value: Value): string {
  if (value === null) return 'null';
  if (typeof value === 'boolean') return value ? 'Yes' : 'No';
  return typeof value === 'number' || typeof value === 'string' ? String(value) : JSON.stringify(value);
}

function renderDataBody(value: Exclude<FlowValue, 'Skip'>, apiBaseUrl: string): ReactElement {
  if ('Text' in value || 'Asset' in value || 'Workspace' in value) return renderPlainValue(value, apiBaseUrl);
  if ('Json' in value) {
    if (!isJsonObject(value.Json)) return <JsonBlock value={value.Json} />;
    const entries = Object.entries(value.Json);
    if (entries.length === 0) return <p className="text-xs text-muted-foreground">Empty structured data object.</p>;
    return (
      <ScrollArea className="max-h-96 rounded-md border border-border">
        <table data-testid="data-output-table" className="w-full border-collapse text-left text-xs">
          <thead>
            <tr className="border-b border-border bg-muted/40 text-muted-foreground">
              <th scope="col" className="px-2.5 py-1.5 font-medium">Key</th>
              <th scope="col" className="px-2.5 py-1.5 font-medium">Type</th>
              <th scope="col" className="px-2.5 py-1.5 font-medium">Value</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-border">
            {entries.map(([key, entryValue]) => (
              <tr key={key} data-testid={`data-output-row-${key}`}>
                <td className="px-2.5 py-1.5 align-top font-mono font-medium text-foreground">{key}</td>
                <td className="px-2.5 py-1.5 align-top"><Badge variant="outline">{inferType(entryValue)}</Badge></td>
                <td className={typeof entryValue === 'number' ? 'px-2.5 py-1.5 align-top font-mono tabular-nums text-foreground' : 'px-2.5 py-1.5 align-top break-words font-mono text-foreground'}>
                  {formatCell(entryValue)}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </ScrollArea>
    );
  }
  return value satisfies never;
}

export const DataOutputRenderer: ComponentType<OutputRendererProps> = ({ value, check, apiBaseUrl }: OutputRendererProps): ReactElement => (
  <OutputFrame value={value} check={check} testId="output-renderer-data">
    {value !== null && value !== 'Skip' ? renderDataBody(value, apiBaseUrl) : null}
  </OutputFrame>
);

export default DataOutputRenderer;
