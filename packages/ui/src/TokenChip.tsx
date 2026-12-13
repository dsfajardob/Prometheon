import type { ReactElement } from 'react';

export interface TokenChipProps {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly compact?: boolean;
  readonly testId?: string;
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
      data-testid={testId}
      title={breakdownTitle}
      className="inline-flex items-center gap-1.5 rounded border border-slate-800 bg-slate-900/90 px-2 py-0.5 font-mono text-[11px] leading-4 tabular-nums text-slate-300"
    >
      {compact ? (
        <span className="font-semibold text-cyan-300">
          {formattedTotal} tok
        </span>
      ) : (
        <>
          <span className="text-slate-400">{formattedInput} in</span>
          <span aria-hidden="true" className="text-slate-600">
            /
          </span>
          <span className="text-slate-400">{formattedOutput} out</span>
          <span aria-hidden="true" className="text-slate-600">
            ·
          </span>
          <span className="font-semibold text-cyan-300">
            {formattedTotal} tok
          </span>
        </>
      )}
    </span>
  );
}
