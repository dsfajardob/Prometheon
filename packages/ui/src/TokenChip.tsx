import type { ReactElement } from 'react';

export interface TokenChipProps {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly compact?: boolean | undefined;
  readonly testId?: string | undefined;
}

const TOKEN_FORMATTER = new Intl.NumberFormat('en-US');

function sanitizeCount(value: number): number {
  if (!Number.isFinite(value) || value < 0) {
    return 0;
  }
  return Math.round(value);
}

function formatTokenCount(value: number): string {
  return TOKEN_FORMATTER.format(sanitizeCount(value));
}

export function TokenChip(props: TokenChipProps): ReactElement {
  const { inputTokens, outputTokens, compact = false, testId } = props;

  const safeInput = sanitizeCount(inputTokens);
  const safeOutput = sanitizeCount(outputTokens);
  const totalTokens = safeInput + safeOutput;

  const formattedInput = formatTokenCount(safeInput);
  const formattedOutput = formatTokenCount(safeOutput);
  const formattedTotal = formatTokenCount(totalTokens);
  const breakdownTitle = `Input: ${formattedInput} | Output: ${formattedOutput} | Total: ${formattedTotal}`;

  return (
    <span
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      title={breakdownTitle}
      className="inline-flex items-center gap-1.5 rounded-sm border border-border bg-muted px-2 py-0.5 font-mono text-[11px] leading-4 tabular-nums text-muted-foreground"
    >
      {compact ? (
        <span className="font-semibold text-foreground">
          {formattedTotal} tok
        </span>
      ) : (
        <>
          <span>{formattedInput} in</span>
          <span aria-hidden="true" className="opacity-50">
            /
          </span>
          <span>{formattedOutput} out</span>
          <span aria-hidden="true" className="opacity-50">
            ·
          </span>
          <span className="font-semibold text-foreground">
            {formattedTotal} tok
          </span>
        </>
      )}
    </span>
  );
}
