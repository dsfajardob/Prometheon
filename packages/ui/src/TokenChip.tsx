import type { ReactElement } from 'react';
import { formatNumber, useI18n } from './i18n';
import { part } from './theming/part';

export interface TokenChipProps {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly compact?: boolean | undefined;
  readonly testId?: string | undefined;
}

function sanitizeCount(value: number): number {
  if (!Number.isFinite(value) || value < 0) {
    return 0;
  }
  return Math.round(value);
}

export function TokenChip(props: TokenChipProps): ReactElement {
  const { inputTokens, outputTokens, compact = false, testId } = props;
  const { locale, t } = useI18n();
  const formatTokenCount = (value: number): string => formatNumber(value, locale);

  const safeInput = sanitizeCount(inputTokens);
  const safeOutput = sanitizeCount(outputTokens);
  const totalTokens = safeInput + safeOutput;

  const formattedInput = formatTokenCount(safeInput);
  const formattedOutput = formatTokenCount(safeOutput);
  const formattedTotal = formatTokenCount(totalTokens);
  const breakdownTitle = t('ui.tokens.breakdown', { input: formattedInput, output: formattedOutput, total: formattedTotal });

  return (
    <span
      {...part('token-chip')}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      title={breakdownTitle}
      className="inline-flex items-center gap-1.5 rounded-sm bg-secondary/70 px-2 py-0.5 font-mono text-[11px] leading-4 tabular-nums text-muted-foreground"
    >
      {compact ? (
        <span className="font-semibold text-foreground">
          {t('ui.tokens.total', { count: formattedTotal })}
        </span>
      ) : (
        <>
          <span>{t('ui.tokens.in', { count: formattedInput })}</span>
          <span aria-hidden="true" className="opacity-50">
            /
          </span>
          <span>{t('ui.tokens.out', { count: formattedOutput })}</span>
          <span aria-hidden="true" className="opacity-50">
            ·
          </span>
          <span className="font-semibold text-foreground">
            {t('ui.tokens.total', { count: formattedTotal })}
          </span>
        </>
      )}
    </span>
  );
}
