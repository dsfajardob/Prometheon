import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  FlowValue,
  OutputRendererProps,
  Value,
} from '@prometheon/contracts';
import {
  Badge,
  ScrollArea,
  ToggleGroup,
  ToggleGroupItem,
  cn,
} from '@prometheon/ui';
import {
  AssetValueSummary,
  OutputFrame,
  WorkspaceValueSummary,
} from './OutputFrame';
import {
  extractJsonValue,
  formatCompactValue,
  formatScalarValue,
  getUniformTableColumns,
  isJsonObject,
  isScalarJsonValue,
} from './outputHelpers';

type DataViewMode = 'formatted' | 'json';

const MAX_NESTED_DEPTH = 4;

function ScalarValueDisplay(props: {
  readonly value: null | boolean | number | string;
}): ReactElement {
  const { value } = props;
  if (value === null) {
    return <span className="font-mono text-xs text-muted-foreground">null</span>;
  }
  if (typeof value === 'boolean') {
    return (
      <Badge tone={value ? 'success' : 'neutral'}>
        {value ? 'true' : 'false'}
      </Badge>
    );
  }
  if (typeof value === 'number') {
    return (
      <span className="text-xs font-medium tabular-nums text-foreground">
        {formatScalarValue(value)}
      </span>
    );
  }
  if (value.length === 0) {
    return <span className="text-xs text-muted-foreground">Empty string</span>;
  }
  return (
    <span className="whitespace-pre-wrap break-words text-xs text-foreground">
      {value}
    </span>
  );
}

function ObjectArrayTable(props: {
  readonly items: readonly Value[];
  readonly columns: readonly string[];
}): ReactElement {
  const { items, columns } = props;

  return (
    <ScrollArea className="max-h-80">
      <table
        data-testid="data-output-table"
        className="w-full border-collapse text-left text-xs"
      >
        <thead>
          <tr className="border-b border-border">
            {columns.map((column) => (
              <th
                key={column}
                scope="col"
                className="px-3 py-2 font-mono text-[11px] font-medium text-muted-foreground"
              >
                {column}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {items.map((item, rowIndex) => {
            const record = isJsonObject(item) ? item : {};
            return (
              <tr
                key={String(rowIndex)}
                className="border-b border-border/50 last:border-b-0"
              >
                {columns.map((column) => {
                  const cell = record[column];
                  return (
                    <td key={column} className="px-3 py-2 align-top">
                      {cell === undefined ? (
                        <span className="text-muted-foreground">-</span>
                      ) : isScalarJsonValue(cell) ? (
                        <ScalarValueDisplay value={cell} />
                      ) : (
                        <span className="font-mono text-[11px] text-muted-foreground">
                          {formatCompactValue(cell)}
                        </span>
                      )}
                    </td>
                  );
                })}
              </tr>
            );
          })}
        </tbody>
      </table>
    </ScrollArea>
  );
}

function StructuredValueView(props: {
  readonly value: Value;
  readonly depth: number;
}): ReactElement {
  const { value, depth } = props;

  if (isScalarJsonValue(value)) {
    return <ScalarValueDisplay value={value} />;
  }

  if (depth >= MAX_NESTED_DEPTH) {
    return (
      <code className="break-all font-mono text-[11px] text-muted-foreground">
        {formatCompactValue(value)}
      </code>
    );
  }

  if (Array.isArray(value)) {
    if (value.length === 0) {
      return <span className="text-xs text-muted-foreground">Empty list</span>;
    }

    const columns = getUniformTableColumns(value);
    if (columns !== null) {
      return <ObjectArrayTable items={value} columns={columns} />;
    }

    return (
      <ol
        data-testid={depth === 0 ? 'data-output-list' : undefined}
        className="flex flex-col gap-1.5"
      >
        {value.map((entry, index) => (
          <li
            key={String(index)}
            className="flex items-baseline gap-2 text-xs text-foreground"
          >
            <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
              {String(index + 1)}.
            </span>
            <div className="min-w-0 flex-1">
              <StructuredValueView value={entry} depth={depth + 1} />
            </div>
          </li>
        ))}
      </ol>
    );
  }

  const entries = Object.entries(value);
  if (entries.length === 0) {
    return <span className="text-xs text-muted-foreground">Empty object</span>;
  }

  return (
    <dl
      data-testid={depth === 0 ? 'data-output-fields' : undefined}
      className={cn(
        'flex flex-col gap-2',
        depth > 0 ? 'border-l border-border pl-3' : undefined,
      )}
    >
      {entries.map(([key, entryValue]) => {
        const isComplex =
          !isScalarJsonValue(entryValue) &&
          !(Array.isArray(entryValue) && entryValue.length === 0) &&
          !(isJsonObject(entryValue) && Object.keys(entryValue).length === 0);

        return (
          <div
            key={key}
            className={cn(
              isComplex
                ? 'flex flex-col gap-1.5'
                : 'grid grid-cols-[minmax(8rem,auto)_1fr] items-baseline gap-x-4 gap-y-1',
            )}
          >
            <dt className="truncate font-mono text-xs text-muted-foreground">
              {key}
            </dt>
            <dd className="min-w-0">
              <StructuredValueView value={entryValue} depth={depth + 1} />
            </dd>
          </div>
        );
      })}
    </dl>
  );
}

function summarizeDataShape(parsed: Value): string {
  if (Array.isArray(parsed)) {
    const columns = getUniformTableColumns(parsed);
    if (columns !== null) {
      const rowLabel = parsed.length === 1 ? '1 row' : `${String(parsed.length)} rows`;
      const colLabel =
        columns.length === 1 ? '1 column' : `${String(columns.length)} columns`;
      return `${rowLabel} · ${colLabel}`;
    }
    return parsed.length === 1 ? '1 item' : `${String(parsed.length)} items`;
  }
  if (isJsonObject(parsed)) {
    const count = Object.keys(parsed).length;
    return count === 1 ? '1 field' : `${String(count)} fields`;
  }
  return 'Scalar value';
}

function renderFallbackDataValue(
  value: Exclude<FlowValue, 'Skip'>,
  apiBaseUrl: string,
): ReactElement {
  if ('Text' in value) {
    return (
      <div className="flex flex-col gap-2">
        <p className="text-xs text-muted-foreground">
          Unstructured text received for a data output.
        </p>
        <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
          <pre
            data-testid="data-output-unstructured"
            className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground"
          >
            {value.Text}
          </pre>
        </ScrollArea>
      </div>
    );
  }
  if ('Asset' in value) {
    return <AssetValueSummary asset={value.Asset} apiBaseUrl={apiBaseUrl} />;
  }
  if ('Workspace' in value) {
    return (
      <WorkspaceValueSummary
        snapshot={value.Workspace}
        apiBaseUrl={apiBaseUrl}
      />
    );
  }
  if ('Json' in value) {
    return (
      <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
        <pre className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground">
          {JSON.stringify(value.Json, null, 2)}
        </pre>
      </ScrollArea>
    );
  }
  return value satisfies never;
}

export function DataOutputRenderer(props: OutputRendererProps): ReactElement {
  const { kind, name, value, check, apiBaseUrl } = props;
  const [viewMode, setViewMode] = useState<DataViewMode>('formatted');
  const extracted = extractJsonValue(value);

  const headerActions =
    extracted !== null ? (
      <ToggleGroup
        value={viewMode}
        onValueChange={(next: string): void => {
          if (next === 'formatted' || next === 'json') {
            setViewMode(next);
          }
        }}
        size="xs"
        ariaLabel="Data output view mode"
        testId="data-output-mode-toggle"
      >
        <ToggleGroupItem
          value="formatted"
          testId="data-output-mode-formatted"
        >
          Formatted
        </ToggleGroupItem>
        <ToggleGroupItem value="json" testId="data-output-mode-json">
          JSON
        </ToggleGroupItem>
      </ToggleGroup>
    ) : undefined;

  const footer =
    extracted !== null ? (
      <span data-testid="data-output-summary">
        {summarizeDataShape(extracted.parsed)}
        {extracted.source === 'parsed-text' ? ' · Parsed from text' : ''}
      </span>
    ) : undefined;

  return (
    <OutputFrame
      kind={kind}
      name={name}
      value={value}
      check={check}
      headerActions={headerActions}
      footer={footer}
      testId="output-renderer-data"
    >
      {extracted !== null ? (
        viewMode === 'json' ? (
          <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
            <pre
              data-testid="data-output-raw-json"
              className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground"
            >
              {JSON.stringify(extracted.parsed, null, 2)}
            </pre>
          </ScrollArea>
        ) : (
          <div
            data-testid="data-output-formatted"
            className="rounded-md bg-muted/50 px-3.5 py-3"
          >
            <StructuredValueView value={extracted.parsed} depth={0} />
          </div>
        )
      ) : value !== null && value !== 'Skip' ? (
        renderFallbackDataValue(value, apiBaseUrl)
      ) : null}
    </OutputFrame>
  );
}

export default DataOutputRenderer;
